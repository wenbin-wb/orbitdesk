# 备份与云同步加密信封契约 v1

- 对应旧实现：
  - `src/backup-manager.cjs`
  - `src/github-sync.cjs`
- 对应 Rust 实现：`crates/orbit-sync`
- 目标：保持 Node 与 Rust 生成的加密信封可互相解密，并固定安全边界

## 公共密码学参数

- KDF：`scrypt`
  - `N = 16384`
  - `r = 8`
  - `p = 1`
  - 派生密钥长度：32 字节
- 对称加密：AES-256-GCM
- 随机源：操作系统安全随机
- 口令长度：8–128 个 UTF-16 码元，拒绝 NUL
- 密钥使用后清零

## 加密备份 `.orbitbackup`

外层：

```json
{
  "format": "orbitdesk-encrypted-backup",
  "version": 1,
  "createdAt": "2026-12-27T12:00:00.000Z",
  "appVersion": "2.0.0",
  "kdf": {
    "algorithm": "scrypt",
    "N": 16384,
    "r": 8,
    "p": 1,
    "salt": "<16-byte base64>"
  },
  "cipher": {
    "algorithm": "aes-256-gcm",
    "iv": "<12-byte base64>",
    "tag": "<16-byte base64>"
  },
  "payload": "<ciphertext base64>"
}
```

- AAD 为固定顺序的规范化认证头 JSON，仅包含：
  `format`, `version`, `createdAt`, `appVersion`, `kdf`, `cipher(algorithm, iv)`。
  `cipher.tag` 与 `payload` 不进入 AAD 对象。
- Base64 必须是规范编码；解码后重新编码必须与原字符串一致。
- 文件上限：
  - 总备份 50 MiB
  - 明文解析载荷 40 MiB
  - 源文件总计 30 MiB
  - `orbit-data.json` 24 MiB
  - `orbit-secret.key` 固定 32 字节
  - `known-hosts` 4 MiB
- 文件白名单仅允许上述三个名称；拒绝未知文件、重复项与非法编码。
- `orbit-data.json` 必须是 JSON 对象，`machines/groups/commands/batchTasks/providers/knowledge` 若存在必须为数组。
- 解密后检查明文载荷里的 `createdAt/appVersion` 与外层一致。

## 云同步信封

外层：

```json
{
  "format": "orbitdesk-github-sync",
  "version": 1,
  "createdAt": "<RFC3339>",
  "kdf": {
    "algorithm": "scrypt",
    "N": 16384,
    "r": 8,
    "p": 1,
    "salt": "<16-byte base64>"
  },
  "cipher": {
    "algorithm": "aes-256-gcm",
    "iv": "<12-byte base64>",
    "tag": "<16-byte base64>"
  },
  "payload": "<ciphertext base64>"
}
```

- AAD 固定为 UTF-8 字节串：`orbitdesk-github-sync:1`。
- 最大文件大小：48 MiB。
- 解密后的 JSON 必须满足：
  - 对象根节点；
  - `format = "orbitdesk-sync-payload"`；
  - `version = 1`；
  - `data` 为对象。
- 错误码：
  - `INVALID_SYNC_PASSPHRASE`
  - `INVALID_SYNC_FILE`
  - `INVALID_SYNC_PAYLOAD`
  - `SYNC_DECRYPT_FAILED`

## 兼容性验证

`crates/orbit-sync` 内置由 Node 旧实现生成的固定测试向量：

- 解密 Node 备份并用相同盐/IV/元数据重新加密，输出逐字节一致。
- 解密 Node 同步信封并用相同盐/IV/时间重新加密，输出逐字节一致。
- 错误口令、元数据篡改、密文篡改、坏 JSON、超限与非法 Base64 必须拒绝。

后续范围：

- 文件系统导出、快照清单、保留策略与恢复编排属于备份管理层。
- GitHub/WebDAV/S3 客户端、同步合并与调度属于云同步服务层；它们复用本契约的信封，不在信封模块内实现网络访问。
