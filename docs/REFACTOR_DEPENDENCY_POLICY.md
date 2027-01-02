# 原生 Rust 依赖与工具链版本策略

- 生效范围：`refactor/native-rust` 及后续原生主线
- 当前核对日期：2027-01-02
- 原则：直接依赖与 Rust 工具链使用当前最新稳定版；不使用 WebView、JS 运行时或 Electron 相关依赖

## 工具链

- Rust：`1.101.0`（`rust-toolchain.toml` 固定，包含 `clippy`、`rustfmt`）
- Cargo 随 Rust 工具链提供
- `Cargo.lock` 必须提交；CI 与发布构建统一使用 `--locked`

## 核心框架版本

| 组件 | 当前版本 | 约束 |
| --- | --- | --- |
| GPUI Kit | `1.2.0` | 精确固定，GPUI 家族必须共享同一版本图 |
| GPUI / gpui-base / gpui-component | `0.3.0 / 1.2.0 / 1.2.0` | 由 GPUI Kit 1.2.0 决定 |
| russh | `0.67.1` | 精确固定；其配套 `ssh-key 0.7.1` 保持兼容，不强行切换到预发布版 |

## 直接依赖

| 依赖 | 当前版本 |
| --- | --- |
| `aes-gcm` | `0.11.1` |
| `alacritty_terminal` | `0.26.0` |
| `async-trait` | `0.1.95` |
| `base64` | `0.23.1` |
| `bytes` | `1.12.2` |
| `futures` | `0.3.34` |
| `getrandom` | `0.4.4` |
| `hex` | `0.4.3` |
| `hmac` | `0.13.0` |
| `jiff` | `1.1.1` |
| `rand` | `0.10.5` |
| `rusqlite` | `0.44.0` |
| `scrypt` | `0.12.0` |
| `serde` / `serde_json` | `1.0.230 / 1.0.158` |
| `sha1` | `0.11.0` |
| `sha2` | `0.11.3` |
| `subtle` | `2.6.1` |
| `tempfile` | `3.27.0` |
| `thiserror` | `2.0.27` |
| `tokio` / `tokio-util` | `1.55.1 / 0.7.20` |
| `tracing` | `0.1.45` |
| `url` | `2.5.9` |
| `uuid` | `1.30.1` |
| `zeroize` | `1.9.2` |

## 升级规则

1. 直接依赖必须跟随 crates.io 最新稳定版；升级后更新本表与 `Cargo.lock`。
2. 预发布版本只允许由已选定的上游稳定版传递引入，不直接升级到 RC/beta。
3. GPUI 家族使用精确版本，升级时 `gpui-kit`、GPUI、组件库和 macro 快照必须作为一个整体验证。
4. 不因“最新”引入 Tauri、WebView、Electron、Node 或 JS 运行时；原生边界优先于版本数字。
5. 每次升级必须跑：

   ```bash
   cargo update
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets --locked -- -D warnings
   cargo test --workspace --locked
   cargo tree -p orbit-desktop -e normal
   ```

6. 上传、加密、SSH、解析器等安全敏感依赖升级时，需同时检查兼容向量与回归测试。
7. 传递依赖若被最新上游限制在旧版本，不以强制覆盖版本的方式破坏上游一致性；记录原因并持续跟随上游更新。
8. Rust 稳定版发布后更新 `rust-toolchain.toml` 与 `rust-version`，在 macOS、Windows、Linux CI 全量通过后合并。
