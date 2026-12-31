# SSH 主机信任与 known_hosts 契约 v1

- 对应旧实现：`src/host-trust.cjs` 与 `src/ssh-backend.cjs` 的主机密钥校验
- 对应 Rust 实现：`crates/orbit-transport/src/known_hosts.rs`、`probe_host_key`、`crates/orbit-runtime/src/browser.rs`
- 目标：首次确认后固定主机密钥，并在后续连接中严格阻止指纹变化

## 信任流程

1. 用户对尚无受信任指纹的节点触发“探测 SSH 主机密钥”。
2. OrbitDesk 只完成 TCP + SSH 密钥交换并捕获服务器公钥，**不发送用户名、密码或私钥**。
3. UI 展示算法与 `SHA256:<base64>` 指纹，由用户显式确认。
4. 确认后同时：
   - 在隔离 `<data_dir>/known-hosts` 原子写入该主机条目；
   - 更新节点记录的 `hostKeyFingerprint`、`hostKeyAlgorithm`、`hostKeyVerifiedAt`。
5. 后续 SSH 连接只接受固定指纹；不匹配返回 `SSH_HOST_KEY_MISMATCH`，不能降级为信任新密钥。

## known_hosts 解析与写入

- 支持：
  - `host`（默认端口 22）；
  - `[host]:port`；
  - 逗号分隔多主机；
  - IPv4、IPv6、普通内网域名与下划线主机名；
  - `ssh-ed25519`、`ecdsa-sha2-*`、`ssh-rsa` 与 `rsa-sha2-256/512` 别名；
  - `sk-ssh-ed25519@openssh.com`、`sk-ecdsa-sha2-nistp256@openssh.com`（依赖底层密钥解析支持）。
- 跳过注释、空行、`@cert-authority` / `@revoked` 标记与暂不支持匹配的哈希主机条目。
- 同一目标存在多个密钥时按安全优先级选择：
  1. `ssh-ed25519`
  2. `sk-ssh-ed25519`
  3. ECDSA
  4. `rsa-sha2-512`
  5. `rsa-sha2-256`
  6. `ssh-rsa`
  7. `sk-ecdsa`
- 更新目标条目时保留其他主机与注释；新文件权限为 `0600`，采用同目录临时文件 + 同步 + 重命名。
- 拒绝符号链接、目录或超过 4 MiB 的 known_hosts 文件。

## 节点指纹来源

1. 节点记录已有 `host_key.fingerprint` 时优先使用。
2. 否则读取隔离 `known-hosts` 的匹配条目。
3. 两者都不存在时返回 `SSH_HOST_KEY_UNKNOWN`，不得直连或临时接受未知密钥。
4. 当前跳板机链路未实现原生 ProxyJump，带 `proxyJump` 的节点返回 `SSH_PROXY_JUMP_UNSUPPORTED`，不会绕过跳板直接连接目标。

## 错误码

- `SSH_HOST_KEY_UNKNOWN`
- `SSH_HOST_KEY_MISMATCH`
- `SSH_PROXY_JUMP_UNSUPPORTED`
- `SSH_KNOWN_HOSTS_UNSAFE`
- `SSH_KNOWN_HOSTS_TOO_LARGE`
- `SSH_PRIVATE_KEY_UNSAFE`
- `SSH_AUTH_FAILED`
- `SSH_TIMEOUT`
- `SSH_ABORTED`

## 连通性检测

- 检测使用严格固定的主机密钥和真实 SSH 认证。
- 成功：写入在线状态、检查时间和连接耗时。
- 认证、网络、协议或指纹错误：写入离线状态与脱敏错误码；不写入凭据或原始密钥。
- 本地配置错误（如缺少私钥文件或不存在可信指纹）直接返回错误，不误改在线状态。

## 必测矩阵

- Node/known_hosts 兼容解析、目标端口、多主机与密钥优先级。
- 探测不发送认证凭据；错误密码与错误固定指纹均拒绝连接。
- 信任后节点和 known_hosts 同时持久化；主机不匹配的探测结果不能写入。
- known_hosts 符号链接、超限、损坏行与并发写入安全。
- 跳板机必须 fail-closed，不能静默直连。
