# 原生 Rust 重构双线开发约定

- Electron 主线：`main`
- 原生 Rust 线：`refactor/native-rust`
- 分支创建基线：`v1.0.1` / `1d81071`
- 切换原则：在 Phase 5 灰度验收完成前，不把 Rust 线合并回 `main`

## 职责

### `main`

- 继续维护和发布 Electron 1.x。
- 承接线上缺陷、安全修复和仍需立即交付的产品功能。
- 保持 `package.json`、Electron 构建、NSIS/MSI/DMG 与现有 1.x 发布流程稳定。

### `refactor/native-rust`

- 承接纯原生 Rust 目标架构、GPUI 桌面壳、Rust 核心和新发布流水线。
- 在切换前保留旧 Electron 源码作为行为对照，不提前删除旧实现。
- 通过独立测试、契约夹具和预发布通道验证原生版本。

## 同步规则

1. `main` 是唯一 Electron 行为基线。Electron 侧的功能修复先进入 `main`，再定期合入 `refactor/native-rust`：

   ```bash
   git switch refactor/native-rust
   git merge main
   ```

2. `refactor/native-rust` 不向 `main` 自动合并；避免未完成的 Rust 代码破坏 1.x 发布。
3. 共享行为契约放在 `docs/contracts/` 和 `docs/REFACTOR_FEATURE_MATRIX.md`。两边改变同一行为时，必须同步更新契约与夹具。
4. 两边版本号与标签分离：
   - Electron 继续使用 `v1.x.y`。
   - Rust 预发布使用 `native-v2.0.0-dev.N` 或独立 Cargo 版本，不使用会触发旧发布工作流的同名标签。
5. 旧线紧急修复若无法直接合并，应在重构分支对应模块补等价回归用例。
6. 冲突优先保留 Electron 线的可发布性；Rust 适配层承担双线语义差异，直到正式切换。

## 文件与 CI 边界

- 旧线继续使用 `src/`、`test/`、`scripts/` 与 Node CI。
- 新线使用 `Cargo.toml`、`crates/`、`apps/`、`.github/workflows/rust-ci.yml`。
- Rust CI 仅在 `refactor/**` 分支和受影响 PR 上运行，不阻塞 Electron 主线。
- Electron 测试继续作为行为资料；Rust 测试不能修改旧测试来“制造通过”。

## 切换门禁

只有同时满足以下条件才进入 Phase 6：

- 原生版本连续多个预发布周期无 P0/P1 数据丢失或不可恢复故障。
- 数据迁移和回滚在三平台真实样本上通过。
- SSH、终端、文件传输、系统中心、AI、同步、组件和服务器内网访问完成功能矩阵验收。
- 原生安装、签名、公证、更新和卸载达到 1.x 发布标准。
- 用户可从原生版本明确回退到 Electron 1.x。
