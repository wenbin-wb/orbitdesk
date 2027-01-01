use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use aes_gcm::aead::{Aead as _, KeyInit as _, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use scrypt::{Params as ScryptParams, scrypt};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;
use thiserror::Error;
use zeroize::Zeroize as _;

pub const SCRYPT_N: u32 = 16_384;
pub const SCRYPT_LOG_N: u8 = 14;
pub const SCRYPT_R: u32 = 8;
pub const SCRYPT_P: u32 = 1;
pub const DATA_KEY_LENGTH: usize = 32;
pub const PASSWORD_HASH_LENGTH: usize = 64;
pub const NONCE_LENGTH: usize = 12;
pub const TAG_LENGTH: usize = 16;
pub const SALT_LENGTH: usize = 16;

pub const MACHINE_SECRET_FIELDS: [(&str, &str); 3] = [
    ("authValue", "authValueEnc"),
    ("keyPass", "keyPassEnc"),
    ("sudoPassword", "sudoPasswordEnc"),
];
pub const PROVIDER_SECRET_FIELDS: [(&str, &str); 1] = [("api_key", "api_key_enc")];
pub const SYNC_SECRET_FIELDS: [&str; 4] =
    ["token", "passphrase", "webdavPassword", "s3SecretAccessKey"];

#[derive(Debug, Error)]
pub enum VaultError {
    #[error("保险库随机数生成失败: {0}")]
    RandomSource(String),
    #[error("保险库密钥派生失败: {0}")]
    KeyDerivation(String),
    #[error("保险库格式无效: {0}")]
    InvalidFormat(String),
    #[error("保险库密钥认证失败")]
    AuthenticationFailed,
    #[error("密文格式无效: {0}")]
    InvalidCiphertext(String),
    #[error("密文不是有效的 UTF-8")]
    InvalidUtf8,
    #[error("敏感字段 '{0}' 必须是字符串")]
    InvalidSecretField(String),
    #[error("JSON 容器必须是对象: {0}")]
    InvalidContainer(String),
    #[error("数据密钥长度无效")]
    InvalidDataKeyLength,
    #[error("密钥文件路径不是安全文件: {0}")]
    UnsafeKeyFile(PathBuf),
    #[error("密钥文件长度无效: 期望 {expected} 字节，实际 {actual} 字节")]
    InvalidKeyFileLength { expected: usize, actual: usize },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl VaultError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::RandomSource(_) => "VAULT_RANDOM_FAILED",
            Self::KeyDerivation(_) => "VAULT_KDF_FAILED",
            Self::InvalidFormat(_) => "VAULT_INVALID_FORMAT",
            Self::AuthenticationFailed => "VAULT_AUTH_FAILED",
            Self::InvalidCiphertext(_) => "VAULT_INVALID_CIPHERTEXT",
            Self::InvalidUtf8 => "VAULT_INVALID_UTF8",
            Self::InvalidSecretField(_) | Self::InvalidContainer(_) => "VAULT_INVALID_SECRET_FIELD",
            Self::InvalidDataKeyLength => "VAULT_INVALID_DATA_KEY",
            Self::UnsafeKeyFile(_) => "VAULT_KEY_FILE_UNSAFE",
            Self::InvalidKeyFileLength { .. } => "VAULT_KEY_FILE_INVALID",
            Self::Io(_) => "VAULT_IO",
        }
    }
}

pub struct DataKey([u8; DATA_KEY_LENGTH]);

impl DataKey {
    pub fn generate() -> Result<Self, VaultError> {
        let mut bytes = [0_u8; DATA_KEY_LENGTH];
        fill_random(&mut bytes)?;
        Ok(Self(bytes))
    }

    pub const fn from_bytes(bytes: [u8; DATA_KEY_LENGTH]) -> Self {
        Self(bytes)
    }

    pub fn from_slice(bytes: &[u8]) -> Result<Self, VaultError> {
        let array: [u8; DATA_KEY_LENGTH] = bytes
            .try_into()
            .map_err(|_| VaultError::InvalidDataKeyLength)?;
        Ok(Self(array))
    }

    pub const fn as_bytes(&self) -> &[u8; DATA_KEY_LENGTH] {
        &self.0
    }
}

impl Clone for DataKey {
    fn clone(&self) -> Self {
        Self(self.0)
    }
}

impl PartialEq for DataKey {
    fn eq(&self, other: &Self) -> bool {
        constant_time_eq(&self.0, &other.0)
    }
}

impl Eq for DataKey {}

impl fmt::Debug for DataKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DataKey([REDACTED])")
    }
}

impl Drop for DataKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Clone)]
pub struct SecretCodec {
    key: DataKey,
}

impl fmt::Debug for SecretCodec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretCodec([REDACTED])")
    }
}

impl SecretCodec {
    pub fn new(key: DataKey) -> Self {
        Self { key }
    }

    pub fn encrypt(&self, plaintext: &str) -> Result<String, VaultError> {
        let mut nonce = [0_u8; NONCE_LENGTH];
        fill_random(&mut nonce)?;
        self.encrypt_with_nonce(plaintext, &nonce)
    }

    fn encrypt_with_nonce(
        &self,
        plaintext: &str,
        nonce: &[u8; NONCE_LENGTH],
    ) -> Result<String, VaultError> {
        let combined = encrypt_aes256_gcm(self.key.as_bytes(), nonce, plaintext.as_bytes(), &[])?;
        let (ciphertext, tag) = split_ciphertext_tag(&combined)?;
        let payload = pack_nonce_tag_ciphertext(nonce, tag, ciphertext);
        Ok(STANDARD.encode(payload))
    }

    pub fn decrypt(&self, encoded: &str) -> Result<String, VaultError> {
        let bytes = decode_base64(encoded, "密文")?;
        if bytes.len() < NONCE_LENGTH + TAG_LENGTH {
            return Err(VaultError::InvalidCiphertext(
                "密文长度不足，缺少 nonce 或认证标签".to_owned(),
            ));
        }
        let payload = unpack_nonce_tag_ciphertext(&bytes)?;
        let plaintext = decrypt_aes256_gcm(
            self.key.as_bytes(),
            payload.nonce,
            payload.tag,
            payload.ciphertext,
            &[],
        )?;
        String::from_utf8(plaintext).map_err(|_| VaultError::InvalidUtf8)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultEnvelope {
    pub version: u32,
    pub algorithm: String,
    #[serde(rename = "N")]
    pub n: u32,
    pub r: u32,
    pub p: u32,
    pub salt: String,
    #[serde(rename = "wrappedKey")]
    pub wrapped_key: String,
}

impl VaultEnvelope {
    pub fn wrap(data_key: &DataKey, password: &str) -> Result<Self, VaultError> {
        let mut salt = [0_u8; SALT_LENGTH];
        let mut nonce = [0_u8; NONCE_LENGTH];
        fill_random(&mut salt)?;
        fill_random(&mut nonce)?;
        Self::wrap_with_material(data_key, password, &salt, &nonce)
    }

    fn wrap_with_material(
        data_key: &DataKey,
        password: &str,
        salt: &[u8; SALT_LENGTH],
        nonce: &[u8; NONCE_LENGTH],
    ) -> Result<Self, VaultError> {
        let mut kek = [0_u8; DATA_KEY_LENGTH];
        let result = (|| {
            derive_scrypt(password.as_bytes(), salt, &mut kek)?;
            let combined = encrypt_aes256_gcm(&kek, nonce, data_key.as_bytes(), &[])?;
            let (ciphertext, tag) = split_ciphertext_tag(&combined)?;
            let wrapped = pack_nonce_tag_ciphertext(nonce, tag, ciphertext);
            Ok(Self {
                version: 1,
                algorithm: "scrypt".to_owned(),
                n: SCRYPT_N,
                r: SCRYPT_R,
                p: SCRYPT_P,
                salt: hex::encode(salt),
                wrapped_key: STANDARD.encode(wrapped),
            })
        })();
        kek.zeroize();
        result
    }

    pub fn unwrap(&self, password: &str) -> Result<DataKey, VaultError> {
        self.validate_format()?;
        let salt = decode_hex(self.salt.as_str(), "salt")?;
        let wrapped = decode_base64(&self.wrapped_key, "wrappedKey")?;
        if wrapped.len() != NONCE_LENGTH + TAG_LENGTH + DATA_KEY_LENGTH {
            return Err(VaultError::InvalidFormat(
                "wrappedKey 必须为 60 字节".to_owned(),
            ));
        }
        let payload = unpack_nonce_tag_ciphertext(&wrapped)?;
        let mut kek = [0_u8; DATA_KEY_LENGTH];
        let result = (|| {
            derive_scrypt(password.as_bytes(), &salt, &mut kek)?;
            let mut plaintext =
                decrypt_aes256_gcm(&kek, payload.nonce, payload.tag, payload.ciphertext, &[])?;
            let key = DataKey::from_slice(&plaintext);
            plaintext.zeroize();
            key
        })();
        kek.zeroize();
        result
    }

    pub fn validate_format(&self) -> Result<(), VaultError> {
        if self.version != 1 || self.algorithm != "scrypt" {
            return Err(VaultError::InvalidFormat("版本或算法不受支持".to_owned()));
        }
        if self.n != SCRYPT_N || self.r != SCRYPT_R || self.p != SCRYPT_P {
            return Err(VaultError::InvalidFormat("scrypt 参数不受支持".to_owned()));
        }
        if self.salt.len() != SALT_LENGTH * 2 {
            return Err(VaultError::InvalidFormat(
                "salt 必须为 32 个十六进制字符".to_owned(),
            ));
        }
        let salt = decode_hex(&self.salt, "salt")
            .map_err(|_| VaultError::InvalidFormat("salt 不是有效十六进制".to_owned()))?;
        if salt.len() != SALT_LENGTH {
            return Err(VaultError::InvalidFormat("salt 必须为 16 字节".to_owned()));
        }
        if self.wrapped_key.is_empty() || self.wrapped_key.len() > 128 {
            return Err(VaultError::InvalidFormat("wrappedKey 格式无效".to_owned()));
        }
        let wrapped = decode_base64(&self.wrapped_key, "wrappedKey")
            .map_err(|_| VaultError::InvalidFormat("wrappedKey 不是有效 Base64".to_owned()))?;
        if wrapped.len() != NONCE_LENGTH + TAG_LENGTH + DATA_KEY_LENGTH {
            return Err(VaultError::InvalidFormat(
                "wrappedKey 必须为 60 字节".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn is_valid_format(&self) -> bool {
        self.validate_format().is_ok()
    }
}

pub fn rewrap_vault(
    vault: &VaultEnvelope,
    current_password: &str,
    new_password: &str,
) -> Result<VaultEnvelope, VaultError> {
    let data_key = vault.unwrap(current_password)?;
    VaultEnvelope::wrap(&data_key, new_password)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PasswordVerification {
    pub ok: bool,
    pub legacy: bool,
}

pub fn hash_password_scrypt(password: &str) -> Result<String, VaultError> {
    let mut salt = [0_u8; SALT_LENGTH];
    fill_random(&mut salt)?;
    hash_password_with_salt(password, &salt)
}

fn hash_password_with_salt(password: &str, salt: &[u8; SALT_LENGTH]) -> Result<String, VaultError> {
    let mut hash = [0_u8; PASSWORD_HASH_LENGTH];
    let result = derive_scrypt(password.as_bytes(), salt, &mut hash);
    if let Err(error) = result {
        hash.zeroize();
        return Err(error);
    }
    let encoded = format!("scrypt${}${}", hex::encode(salt), hex::encode(hash));
    hash.zeroize();
    Ok(encoded)
}

pub fn verify_password_hash(password: &str, stored_hash: &str) -> PasswordVerification {
    if stored_hash.is_empty() {
        return PasswordVerification::default();
    }
    if let Some(rest) = stored_hash.strip_prefix("scrypt$") {
        let parts = rest.split('$').collect::<Vec<_>>();
        if parts.len() != 2 {
            return PasswordVerification::default();
        }
        let Ok(salt) = decode_hex(parts[0], "salt") else {
            return PasswordVerification::default();
        };
        let Ok(expected) = decode_hex(parts[1], "hash") else {
            return PasswordVerification::default();
        };
        if salt.len() < 8
            || expected.len() < 16
            || expected.len() > 4096
            || !is_lowercase_or_uppercase_hex(parts[0])
            || !is_lowercase_or_uppercase_hex(parts[1])
        {
            return PasswordVerification::default();
        }
        let mut actual = vec![0_u8; expected.len()];
        let result = derive_scrypt(password.as_bytes(), &salt, &mut actual);
        let ok = match result {
            Ok(()) => constant_time_eq(&actual, &expected),
            Err(_) => false,
        };
        actual.zeroize();
        return PasswordVerification { ok, legacy: false };
    }
    if stored_hash.len() == 64 && is_lowercase_or_uppercase_hex(stored_hash) {
        let Ok(expected) = decode_hex(stored_hash, "legacy hash") else {
            return PasswordVerification::default();
        };
        let actual = Sha256::digest(password.as_bytes());
        return PasswordVerification {
            ok: constant_time_eq(actual.as_slice(), &expected),
            legacy: true,
        };
    }
    PasswordVerification::default()
}

pub fn read_key_file(path: &Path) -> Result<Option<DataKey>, VaultError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(VaultError::UnsafeKeyFile(path.to_path_buf()));
    }
    crate::restrict_private_path(path, false)?;
    let mut bytes = fs::read(path)?;
    let result = if bytes.len() != DATA_KEY_LENGTH {
        Err(VaultError::InvalidKeyFileLength {
            expected: DATA_KEY_LENGTH,
            actual: bytes.len(),
        })
    } else {
        DataKey::from_slice(&bytes)
    };
    bytes.zeroize();
    result.map(Some)
}

pub fn write_key_file_atomic(path: &Path, key: &DataKey) -> Result<(), VaultError> {
    let parent = parent_directory(path);
    fs::create_dir_all(parent)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(VaultError::UnsafeKeyFile(path.to_path_buf()));
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let temporary = temporary_key_path(path)?;
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        crate::restrict_private_path(&temporary, false)?;
        file.write_all(key.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

pub fn remove_key_file(path: &Path) -> Result<bool, VaultError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(VaultError::UnsafeKeyFile(path.to_path_buf()));
    }
    let mut overwrite = [0_u8; DATA_KEY_LENGTH];
    fill_random(&mut overwrite)?;
    let overwrite_result: Result<(), VaultError> = (|| {
        let mut options = OpenOptions::new();
        options.write(true).truncate(true);
        let mut file = options.open(path)?;
        file.write_all(&overwrite)?;
        file.sync_all()?;
        Ok(())
    })();
    overwrite.zeroize();
    overwrite_result?;
    fs::remove_file(path)?;
    Ok(true)
}

pub fn ensure_key_file(path: &Path) -> Result<DataKey, VaultError> {
    if let Some(key) = read_key_file(path)? {
        return Ok(key);
    }
    let key = DataKey::generate()?;
    if create_key_file_exclusive(path, &key)? {
        return Ok(key);
    }
    read_key_file(path)?.ok_or_else(|| VaultError::UnsafeKeyFile(path.to_path_buf()))
}

/// Creates the data key file without ever replacing an existing one. The key
/// is written to a private temporary file and then hard-linked into place; a
/// concurrent creator wins the race and every other caller reads that key.
fn create_key_file_exclusive(path: &Path, key: &DataKey) -> Result<bool, VaultError> {
    let parent = parent_directory(path);
    fs::create_dir_all(parent)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            return Err(VaultError::UnsafeKeyFile(path.to_path_buf()));
        }
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let temporary = temporary_key_path(path)?;
    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        crate::restrict_private_path(&temporary, false)?;
        file.write_all(key.as_bytes())?;
        file.sync_all()?;
        drop(file);
        match fs::hard_link(&temporary, path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(VaultError::from(error)),
        }
    })();
    let _ = fs::remove_file(&temporary);
    result
}

pub fn hydrate_workspace_secrets(
    workspace: &mut Value,
    codec: &SecretCodec,
) -> Result<(), VaultError> {
    let object = workspace
        .as_object_mut()
        .ok_or_else(|| VaultError::InvalidContainer("workspace".to_owned()))?;
    if let Some(machines) = object.get_mut("machines").and_then(Value::as_array_mut) {
        for machine in machines {
            if machine.is_object() {
                hydrate_machine_secret_fields(machine, codec)?;
            }
        }
    }
    if let Some(providers) = object.get_mut("providers").and_then(Value::as_array_mut) {
        for provider in providers {
            if provider.is_object() {
                hydrate_provider_secret_fields(provider, codec)?;
            }
        }
    }
    if let Some(sync) = object
        .get_mut("settings")
        .and_then(Value::as_object_mut)
        .and_then(|settings| settings.get_mut("githubSync"))
        .and_then(Value::as_object_mut)
    {
        hydrate_sync_secret_object(sync, codec)?;
    }
    Ok(())
}

pub fn seal_workspace_secrets(
    workspace: &mut Value,
    codec: &SecretCodec,
) -> Result<(), VaultError> {
    let object = workspace
        .as_object_mut()
        .ok_or_else(|| VaultError::InvalidContainer("workspace".to_owned()))?;
    if let Some(machines) = object.get_mut("machines").and_then(Value::as_array_mut) {
        for machine in machines {
            if machine.is_object() {
                seal_machine_secret_fields(machine, codec)?;
            }
        }
    }
    if let Some(providers) = object.get_mut("providers").and_then(Value::as_array_mut) {
        for provider in providers {
            if provider.is_object() {
                seal_provider_secret_fields(provider, codec)?;
            }
        }
    }
    if let Some(sync) = object
        .get_mut("settings")
        .and_then(Value::as_object_mut)
        .and_then(|settings| settings.get_mut("githubSync"))
        .and_then(Value::as_object_mut)
    {
        seal_sync_secret_object(sync, codec)?;
    }
    Ok(())
}

pub fn hydrate_machine_secret_fields(
    machine: &mut Value,
    codec: &SecretCodec,
) -> Result<(), VaultError> {
    let object = object_mut(machine, "machine")?;
    hydrate_secret_pairs(object, codec, &MACHINE_SECRET_FIELDS)
}

pub fn seal_machine_secret_fields(
    machine: &mut Value,
    codec: &SecretCodec,
) -> Result<(), VaultError> {
    let object = object_mut(machine, "machine")?;
    seal_secret_pairs(object, codec, &MACHINE_SECRET_FIELDS)?;
    object.remove("password");
    Ok(())
}

pub fn hydrate_provider_secret_fields(
    provider: &mut Value,
    codec: &SecretCodec,
) -> Result<(), VaultError> {
    let object = object_mut(provider, "provider")?;
    hydrate_secret_pairs(object, codec, &PROVIDER_SECRET_FIELDS)
}

pub fn seal_provider_secret_fields(
    provider: &mut Value,
    codec: &SecretCodec,
) -> Result<(), VaultError> {
    let object = object_mut(provider, "provider")?;
    seal_secret_pairs(object, codec, &PROVIDER_SECRET_FIELDS)
}

pub fn hydrate_sync_secret_fields(sync: &mut Value, codec: &SecretCodec) -> Result<(), VaultError> {
    let object = object_mut(sync, "githubSync")?;
    hydrate_sync_secret_object(object, codec)
}

pub fn seal_sync_secret_fields(sync: &mut Value, codec: &SecretCodec) -> Result<(), VaultError> {
    let object = object_mut(sync, "githubSync")?;
    seal_sync_secret_object(object, codec)
}

fn hydrate_secret_pairs(
    object: &mut Map<String, Value>,
    codec: &SecretCodec,
    pairs: &[(&str, &str)],
) -> Result<(), VaultError> {
    for (plain_field, encrypted_field) in pairs {
        let Some(value) = object.get(*encrypted_field) else {
            continue;
        };
        let encoded = value
            .as_str()
            .ok_or_else(|| VaultError::InvalidSecretField((*encrypted_field).to_owned()))?;
        if encoded.is_empty() {
            continue;
        }
        let decrypted = codec.decrypt(encoded)?;
        object.insert((*plain_field).to_owned(), Value::String(decrypted));
    }
    Ok(())
}

fn seal_secret_pairs(
    object: &mut Map<String, Value>,
    codec: &SecretCodec,
    pairs: &[(&str, &str)],
) -> Result<(), VaultError> {
    for (plain_field, encrypted_field) in pairs {
        let Some(value) = object.get(*plain_field).cloned() else {
            continue;
        };
        let plaintext = value
            .as_str()
            .ok_or_else(|| VaultError::InvalidSecretField((*plain_field).to_owned()))?;
        if plaintext.is_empty() {
            object.remove(*encrypted_field);
        } else {
            let encrypted = codec.encrypt(plaintext)?;
            object.insert((*encrypted_field).to_owned(), Value::String(encrypted));
        }
        object.remove(*plain_field);
    }
    Ok(())
}

fn hydrate_sync_secret_object(
    object: &mut Map<String, Value>,
    codec: &SecretCodec,
) -> Result<(), VaultError> {
    for field in SYNC_SECRET_FIELDS {
        let encrypted_field = format!("{field}Enc");
        let Some(value) = object.get(&encrypted_field) else {
            continue;
        };
        let encoded = value
            .as_str()
            .ok_or_else(|| VaultError::InvalidSecretField(encrypted_field.clone()))?;
        if encoded.is_empty() {
            continue;
        }
        let decrypted = codec.decrypt(encoded)?;
        object.insert(field.to_owned(), Value::String(decrypted));
    }
    Ok(())
}

fn seal_sync_secret_object(
    object: &mut Map<String, Value>,
    codec: &SecretCodec,
) -> Result<(), VaultError> {
    for field in SYNC_SECRET_FIELDS {
        let Some(value) = object.get(field).cloned() else {
            continue;
        };
        let plaintext = value
            .as_str()
            .ok_or_else(|| VaultError::InvalidSecretField(field.to_owned()))?;
        if !plaintext.is_empty() {
            let encrypted = codec.encrypt(plaintext)?;
            object.insert(format!("{field}Enc"), Value::String(encrypted));
        }
        object.remove(field);
    }
    Ok(())
}

fn object_mut<'a>(
    value: &'a mut Value,
    label: &str,
) -> Result<&'a mut Map<String, Value>, VaultError> {
    value
        .as_object_mut()
        .ok_or_else(|| VaultError::InvalidContainer(label.to_owned()))
}

fn derive_scrypt(password: &[u8], salt: &[u8], output: &mut [u8]) -> Result<(), VaultError> {
    let params = ScryptParams::new(SCRYPT_LOG_N, SCRYPT_R, SCRYPT_P)
        .map_err(|_| VaultError::KeyDerivation("scrypt 参数无效".to_owned()))?;
    scrypt(password, salt, &params, output)
        .map_err(|_| VaultError::KeyDerivation("scrypt 输出长度无效".to_owned()))
}

fn encrypt_aes256_gcm(
    key: &[u8; DATA_KEY_LENGTH],
    nonce: &[u8; NONCE_LENGTH],
    plaintext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, VaultError> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|_| VaultError::KeyDerivation("AES-256-GCM 密钥无效".to_owned()))?;
    cipher
        .encrypt(
            &Nonce::from(*nonce),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| VaultError::AuthenticationFailed)
}

fn decrypt_aes256_gcm(
    key: &[u8; DATA_KEY_LENGTH],
    nonce: &[u8],
    tag: &[u8],
    ciphertext: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>, VaultError> {
    if nonce.len() != NONCE_LENGTH || tag.len() != TAG_LENGTH {
        return Err(VaultError::InvalidCiphertext(
            "nonce 或认证标签长度无效".to_owned(),
        ));
    }
    let nonce: [u8; NONCE_LENGTH] = nonce
        .try_into()
        .map_err(|_| VaultError::InvalidCiphertext("nonce 长度无效".to_owned()))?;
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|_| VaultError::KeyDerivation("AES-256-GCM 密钥无效".to_owned()))?;
    let mut combined = Vec::with_capacity(ciphertext.len() + tag.len());
    combined.extend_from_slice(ciphertext);
    combined.extend_from_slice(tag);
    cipher
        .decrypt(
            &Nonce::from(nonce),
            Payload {
                msg: &combined,
                aad,
            },
        )
        .map_err(|_| VaultError::AuthenticationFailed)
}

fn split_ciphertext_tag(combined: &[u8]) -> Result<(&[u8], &[u8]), VaultError> {
    if combined.len() < TAG_LENGTH {
        return Err(VaultError::InvalidCiphertext("密文缺少认证标签".to_owned()));
    }
    let split_at = combined.len() - TAG_LENGTH;
    Ok((&combined[..split_at], &combined[split_at..]))
}

fn pack_nonce_tag_ciphertext(nonce: &[u8], tag: &[u8], ciphertext: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(nonce.len() + tag.len() + ciphertext.len());
    payload.extend_from_slice(nonce);
    payload.extend_from_slice(tag);
    payload.extend_from_slice(ciphertext);
    payload
}

struct CiphertextParts<'a> {
    nonce: &'a [u8],
    tag: &'a [u8],
    ciphertext: &'a [u8],
}

fn unpack_nonce_tag_ciphertext(payload: &[u8]) -> Result<CiphertextParts<'_>, VaultError> {
    if payload.len() < NONCE_LENGTH + TAG_LENGTH {
        return Err(VaultError::InvalidCiphertext("密文长度不足".to_owned()));
    }
    let (nonce, rest) = payload.split_at(NONCE_LENGTH);
    let (tag, ciphertext) = rest.split_at(TAG_LENGTH);
    Ok(CiphertextParts {
        nonce,
        tag,
        ciphertext,
    })
}

fn fill_random(bytes: &mut [u8]) -> Result<(), VaultError> {
    getrandom::fill(bytes).map_err(|error| VaultError::RandomSource(error.to_string()))
}

fn decode_base64(value: &str, label: &str) -> Result<Vec<u8>, VaultError> {
    if value.is_empty() {
        return Err(VaultError::InvalidFormat(format!("{label} 为空")));
    }
    STANDARD
        .decode(value)
        .or_else(|_| STANDARD_NO_PAD.decode(value))
        .map_err(|_| VaultError::InvalidFormat(format!("{label} 不是有效 Base64")))
}

fn decode_hex(value: &str, label: &str) -> Result<Vec<u8>, VaultError> {
    hex::decode(value).map_err(|_| VaultError::InvalidFormat(format!("{label} 不是有效十六进制")))
}

fn is_lowercase_or_uppercase_hex(value: &str) -> bool {
    value.len().is_multiple_of(2) && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len() && bool::from(left.ct_eq(right))
}

fn parent_directory(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn temporary_key_path(path: &Path) -> Result<PathBuf, VaultError> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| VaultError::UnsafeKeyFile(path.to_path_buf()))?;
    let mut suffix = [0_u8; 8];
    fill_random(&mut suffix)?;
    Ok(parent_directory(path).join(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        hex::encode(suffix)
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../tests/fixtures/vault-node-vectors.json"))
            .expect("fixture")
    }

    fn fixture_data_key(value: &Value) -> DataKey {
        let bytes = hex::decode(value["dataKeyHex"].as_str().expect("data key")).expect("hex");
        DataKey::from_slice(&bytes).expect("data key")
    }

    #[test]
    fn node_password_hash_and_secret_ciphertext_match_byte_for_byte() {
        let fixture = fixture();
        let password = fixture["password"].as_str().expect("password");
        let salt: [u8; SALT_LENGTH] = hex::decode(fixture["fixedSaltHex"].as_str().expect("salt"))
            .expect("hex")
            .try_into()
            .expect("salt length");
        assert_eq!(
            hash_password_with_salt(password, &salt).expect("hash"),
            fixture["passwordHash"].as_str().expect("password hash")
        );

        let verification = verify_password_hash(
            password,
            fixture["passwordHash"].as_str().expect("password hash"),
        );
        assert!(verification.ok);
        assert!(!verification.legacy);

        let legacy = verify_password_hash(
            password,
            fixture["legacyPasswordSha256"]
                .as_str()
                .expect("legacy hash"),
        );
        assert!(legacy.ok);
        assert!(legacy.legacy);

        let codec = SecretCodec::new(fixture_data_key(&fixture));
        let nonce: [u8; NONCE_LENGTH] =
            hex::decode(fixture["secretNonceHex"].as_str().expect("nonce"))
                .expect("hex")
                .try_into()
                .expect("nonce length");
        let encrypted = codec
            .encrypt_with_nonce(
                fixture["secretPlaintext"].as_str().expect("plaintext"),
                &nonce,
            )
            .expect("encrypt");
        assert_eq!(
            encrypted,
            fixture["secretCiphertextBase64"]
                .as_str()
                .expect("ciphertext")
        );
        assert_eq!(
            codec
                .decrypt(
                    fixture["secretCiphertextBase64"]
                        .as_str()
                        .expect("ciphertext")
                )
                .expect("decrypt"),
            fixture["secretPlaintext"].as_str().expect("plaintext")
        );
    }

    #[test]
    fn node_vault_envelope_wraps_the_same_dek_and_unwraps_compatibility_vector() {
        let fixture = fixture();
        let data_key = fixture_data_key(&fixture);
        let password = fixture["vaultPassword"].as_str().expect("password");
        let salt: [u8; SALT_LENGTH] =
            hex::decode(fixture["vaultSaltHex"].as_str().expect("vault salt"))
                .expect("salt hex")
                .try_into()
                .expect("salt length");
        let nonce: [u8; NONCE_LENGTH] =
            hex::decode(fixture["vaultIvHex"].as_str().expect("vault iv"))
                .expect("iv hex")
                .try_into()
                .expect("iv length");
        let wrapped =
            VaultEnvelope::wrap_with_material(&data_key, password, &salt, &nonce).expect("wrap");
        assert_eq!(
            serde_json::to_value(&wrapped).expect("serialize"),
            fixture["vault"]
        );

        let parsed: VaultEnvelope =
            serde_json::from_value(fixture["vault"].clone()).expect("deserialize envelope");
        assert_eq!(parsed.unwrap(password).expect("unwrap"), data_key);
    }

    #[test]
    fn ensure_key_file_has_a_single_winner_under_concurrency() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("data.key");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let handles = (0..8)
            .map(|_| {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    ensure_key_file(&path).expect("ensure key")
                })
            })
            .collect::<Vec<_>>();
        let keys = handles
            .into_iter()
            .map(|handle| handle.join().expect("join"))
            .collect::<Vec<_>>();
        assert!(keys.iter().all(|key| key.as_bytes() == keys[0].as_bytes()));
        assert_eq!(
            read_key_file(&path)
                .expect("read key")
                .expect("key exists")
                .as_bytes(),
            keys[0].as_bytes()
        );
    }
}
