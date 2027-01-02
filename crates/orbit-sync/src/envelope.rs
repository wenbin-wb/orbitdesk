use aes_gcm::aead::{Aead as _, KeyInit as _, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use scrypt::{Params as ScryptParams, scrypt};
use thiserror::Error;
use zeroize::Zeroize as _;

pub(crate) const SCRYPT_N: u32 = 16_384;
pub(crate) const SCRYPT_LOG_N: u8 = 14;
pub(crate) const SCRYPT_R: u32 = 8;
pub(crate) const SCRYPT_P: u32 = 1;
pub(crate) const SALT_LENGTH: usize = 16;
pub(crate) const IV_LENGTH: usize = 12;
pub(crate) const TAG_LENGTH: usize = 16;
pub(crate) const KEY_LENGTH: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EnvelopeError {
    #[error("备份口令格式无效")]
    InvalidBackupPassword,
    #[error("备份口令长度需为 8–128 个字符")]
    BackupPasswordLength,
    #[error("备份口令包含非法字符")]
    BackupPasswordNull,
    #[error("同步口令长度需为 8–128 个字符")]
    InvalidSyncPassphrase,
    #[error("备份文件为空")]
    EmptyBackup,
    #[error("备份文件超过安全上限")]
    BackupTooLarge,
    #[error("备份明文载荷超过安全上限")]
    PayloadTooLarge,
    #[error("工作区文件超过安全上限")]
    WorkspaceTooLarge,
    #[error("不是有效的 OrbitDesk 备份文件")]
    InvalidBackupFormat,
    #[error("备份格式或版本不受支持")]
    UnsupportedBackupFormat,
    #[error("备份创建时间无效")]
    InvalidBackupCreatedAt,
    #[error("备份版本信息无效")]
    InvalidBackupAppVersion,
    #[error("备份密钥派生参数无效")]
    InvalidBackupKdf,
    #[error("备份加密参数无效")]
    InvalidBackupCipher,
    #[error("备份完整性字段无效")]
    InvalidBackupIntegrity,
    #[error("备份完整性校验失败，文件可能已损坏或被篡改")]
    BackupIntegrityFailed,
    #[error("备份字段编码无效")]
    InvalidBackupBase64,
    #[error("备份字段长度无效")]
    InvalidBackupFieldLength,
    #[error("备份口令错误，或备份文件已被篡改")]
    BackupAuthFailed,
    #[error("备份内容不是有效的 JSON")]
    BackupInvalidJson,
    #[error("备份载荷格式无效")]
    BackupInvalidPayload,
    #[error("备份元数据不一致")]
    BackupMetadataMismatch,
    #[error("备份包含不允许的文件路径")]
    BackupForbiddenFile,
    #[error("备份包含重复文件")]
    BackupDuplicateFile,
    #[error("备份文件编码不受支持")]
    BackupUnsupportedEncoding,
    #[error("备份文件内容无效")]
    BackupInvalidFile,
    #[error("工作区数据文件缺失，无法完成备份")]
    BackupSourceMissing,
    #[error("不是有效的 OrbitDesk GitHub 同步文件")]
    InvalidSyncFile,
    #[error("同步文件加密参数不受支持")]
    UnsupportedSyncCipher,
    #[error("同步文件内容不完整")]
    IncompleteSyncEnvelope,
    #[error("同步文件超过安全上限")]
    SyncFileTooLarge,
    #[error("同步口令错误或同步文件已损坏")]
    SyncDecryptFailed,
    #[error("同步文件数据结构无效")]
    InvalidSyncPayload,
    #[error("随机数生成失败: {0}")]
    RandomSource(String),
    #[error("密钥派生失败")]
    KeyDerivation,
}

impl EnvelopeError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidBackupPassword => "INVALID_BACKUP_PASSWORD",
            Self::BackupPasswordLength => "INVALID_BACKUP_PASSWORD",
            Self::BackupPasswordNull => "INVALID_BACKUP_PASSWORD",
            Self::InvalidSyncPassphrase => "INVALID_SYNC_PASSPHRASE",
            Self::EmptyBackup
            | Self::InvalidBackupFormat
            | Self::UnsupportedBackupFormat
            | Self::InvalidBackupCreatedAt
            | Self::InvalidBackupAppVersion
            | Self::InvalidBackupKdf
            | Self::InvalidBackupCipher
            | Self::InvalidBackupIntegrity
            | Self::InvalidBackupBase64
            | Self::InvalidBackupFieldLength
            | Self::BackupMetadataMismatch
            | Self::BackupUnsupportedEncoding => "INVALID_BACKUP_FORMAT",
            Self::BackupTooLarge
            | Self::PayloadTooLarge
            | Self::WorkspaceTooLarge
            | Self::SyncFileTooLarge => "BACKUP_TOO_LARGE",
            Self::BackupAuthFailed => "BACKUP_AUTH_FAILED",
            Self::BackupIntegrityFailed => "BACKUP_INTEGRITY_FAILED",
            Self::BackupInvalidJson | Self::BackupInvalidPayload => "BACKUP_INVALID_CONTENT",
            Self::BackupForbiddenFile | Self::BackupDuplicateFile | Self::BackupInvalidFile => {
                "BACKUP_INVALID_CONTENT"
            }
            Self::BackupSourceMissing => "BACKUP_SOURCE_MISSING",
            Self::InvalidSyncFile | Self::UnsupportedSyncCipher | Self::IncompleteSyncEnvelope => {
                "INVALID_SYNC_FILE"
            }
            Self::SyncDecryptFailed => "SYNC_DECRYPT_FAILED",
            Self::InvalidSyncPayload => "INVALID_SYNC_PAYLOAD",
            Self::RandomSource(_) | Self::KeyDerivation => "ENVELOPE_CRYPTO_FAILED",
        }
    }
}

pub(crate) fn validate_backup_password(password: &str) -> Result<(), EnvelopeError> {
    if password.contains('\0') {
        return Err(EnvelopeError::BackupPasswordNull);
    }
    let length = password.encode_utf16().count();
    if !(8..=128).contains(&length) {
        return Err(EnvelopeError::BackupPasswordLength);
    }
    Ok(())
}

pub(crate) fn validate_sync_passphrase(passphrase: &str) -> Result<(), EnvelopeError> {
    let length = passphrase.encode_utf16().count();
    if !(8..=128).contains(&length) || passphrase.contains('\0') {
        return Err(EnvelopeError::InvalidSyncPassphrase);
    }
    Ok(())
}

pub(crate) fn derive_key(password: &str, salt: &[u8]) -> Result<[u8; KEY_LENGTH], EnvelopeError> {
    let parameters = ScryptParams::new(SCRYPT_LOG_N, SCRYPT_R, SCRYPT_P)
        .map_err(|_| EnvelopeError::KeyDerivation)?;
    let mut key = [0_u8; KEY_LENGTH];
    if scrypt(password.as_bytes(), salt, &parameters, &mut key).is_err() {
        key.zeroize();
        return Err(EnvelopeError::KeyDerivation);
    }
    Ok(key)
}

pub(crate) fn encrypt_payload(
    key: &[u8; KEY_LENGTH],
    iv: &[u8; IV_LENGTH],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, EnvelopeError> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| EnvelopeError::KeyDerivation)?;
    cipher
        .encrypt(
            &Nonce::from(*iv),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| EnvelopeError::KeyDerivation)
}

pub(crate) fn decrypt_payload(
    key: &[u8; KEY_LENGTH],
    iv: &[u8; IV_LENGTH],
    tag: &[u8; TAG_LENGTH],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, EnvelopeError> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| EnvelopeError::KeyDerivation)?;
    let mut combined = Vec::with_capacity(ciphertext.len() + TAG_LENGTH);
    combined.extend_from_slice(ciphertext);
    combined.extend_from_slice(tag);
    cipher
        .decrypt(
            &Nonce::from(*iv),
            Payload {
                msg: &combined,
                aad,
            },
        )
        .map_err(|_| EnvelopeError::BackupAuthFailed)
}

pub(crate) fn fill_random(output: &mut [u8]) -> Result<(), EnvelopeError> {
    getrandom::fill(output).map_err(|error| EnvelopeError::RandomSource(error.to_string()))
}

pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

pub(crate) fn decode_strict_base64(
    value: &str,
    allow_empty: bool,
    expected_length: Option<usize>,
    max_bytes: Option<usize>,
) -> Result<Vec<u8>, EnvelopeError> {
    if value.is_empty() {
        if allow_empty {
            return Ok(Vec::new());
        }
        return Err(EnvelopeError::InvalidBackupBase64);
    }
    if !value.len().is_multiple_of(4)
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
    {
        return Err(EnvelopeError::InvalidBackupBase64);
    }
    let decoded = STANDARD
        .decode(value)
        .map_err(|_| EnvelopeError::InvalidBackupBase64)?;
    if STANDARD.encode(&decoded) != value {
        return Err(EnvelopeError::InvalidBackupBase64);
    }
    if expected_length.is_some_and(|length| decoded.len() != length) {
        return Err(EnvelopeError::InvalidBackupFieldLength);
    }
    if max_bytes.is_some_and(|limit| decoded.len() > limit) {
        return Err(EnvelopeError::BackupTooLarge);
    }
    Ok(decoded)
}

pub(crate) fn timestamp_now() -> String {
    jiff::Timestamp::now().to_string()
}

pub(crate) fn validate_timestamp(value: &str) -> bool {
    !value.is_empty()
        && value.encode_utf16().count() <= 64
        && value.parse::<jiff::Timestamp>().is_ok()
}

pub(crate) fn fixed<const N: usize>(bytes: &[u8]) -> Result<[u8; N], EnvelopeError> {
    bytes
        .try_into()
        .map_err(|_| EnvelopeError::InvalidBackupFieldLength)
}
