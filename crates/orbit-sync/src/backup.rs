use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroize as _;

use crate::envelope::{
    EnvelopeError, IV_LENGTH, KEY_LENGTH, SALT_LENGTH, SCRYPT_N, SCRYPT_P, SCRYPT_R, TAG_LENGTH,
    decode_strict_base64, decrypt_payload, derive_key, encode_base64, encrypt_payload, fill_random,
    fixed, timestamp_now, validate_backup_password, validate_timestamp,
};

pub const BACKUP_FORMAT: &str = "orbitdesk-encrypted-backup";
pub const BACKUP_VERSION: u32 = 1;
pub const PAYLOAD_FORMAT: &str = "orbitdesk-workspace-payload";
pub const PAYLOAD_VERSION: u32 = 1;
pub const MAX_BACKUP_BYTES: usize = 50 * 1024 * 1024;
pub const MAX_PAYLOAD_BYTES: usize = 40 * 1024 * 1024;
pub const MAX_SOURCE_TOTAL_BYTES: usize = 30 * 1024 * 1024;
pub const ALLOWED_WORKSPACE_FILES: [&str; 3] =
    ["orbit-data.json", "orbit-secret.key", "known-hosts"];
const REQUIRED_WORKSPACE_FILE: &str = "orbit-data.json";
const MAX_DATA_FILE_BYTES: usize = 24 * 1024 * 1024;
const MAX_SECRET_KEY_FILE_BYTES: usize = 32;
const MAX_KNOWN_HOSTS_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupMetadata {
    pub created_at: String,
    pub app_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncryptedBackup {
    pub bytes: Vec<u8>,
    pub metadata: BackupMetadata,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecryptedBackup {
    pub files: BTreeMap<String, Vec<u8>>,
    pub metadata: BackupMetadata,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupEnvelope {
    pub format: String,
    pub version: u32,
    pub created_at: String,
    pub app_version: String,
    pub kdf: BackupKdf,
    pub cipher: BackupCipher,
    pub payload: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupKdf {
    pub algorithm: String,
    #[serde(rename = "N")]
    pub n: u32,
    pub r: u32,
    pub p: u32,
    pub salt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupCipher {
    pub algorithm: String,
    pub iv: String,
    pub tag: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupPayload {
    format: String,
    version: u32,
    created_at: String,
    app_version: String,
    files: Vec<BackupPayloadFile>,
}

#[derive(Debug, Serialize, Deserialize)]
struct BackupPayloadFile {
    name: String,
    encoding: String,
    data: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthenticatedHeader<'a> {
    format: &'a str,
    version: u32,
    created_at: &'a str,
    app_version: &'a str,
    kdf: AuthenticatedKdf<'a>,
    cipher: AuthenticatedCipher<'a>,
}

#[derive(Debug, Serialize)]
struct AuthenticatedKdf<'a> {
    algorithm: &'a str,
    #[serde(rename = "N")]
    n: u32,
    r: u32,
    p: u32,
    salt: &'a str,
}

#[derive(Debug, Serialize)]
struct AuthenticatedCipher<'a> {
    algorithm: &'a str,
    iv: &'a str,
}

pub fn encrypt_backup_files(
    files: &BTreeMap<String, Vec<u8>>,
    password: &str,
    metadata: Option<BackupMetadata>,
) -> Result<EncryptedBackup, EnvelopeError> {
    validate_backup_password(password)?;
    let metadata = normalize_metadata(metadata)?;
    let mut salt = [0_u8; SALT_LENGTH];
    let mut iv = [0_u8; IV_LENGTH];
    fill_random(&mut salt)?;
    fill_random(&mut iv)?;
    encrypt_with_material(files, password, &metadata, &salt, &iv)
}

fn encrypt_with_material(
    files: &BTreeMap<String, Vec<u8>>,
    password: &str,
    metadata: &BackupMetadata,
    salt: &[u8; SALT_LENGTH],
    iv: &[u8; IV_LENGTH],
) -> Result<EncryptedBackup, EnvelopeError> {
    validate_backup_password(password)?;
    let validated = validate_workspace_files(files, true)?;
    let payload = BackupPayload {
        format: PAYLOAD_FORMAT.to_owned(),
        version: PAYLOAD_VERSION,
        created_at: metadata.created_at.clone(),
        app_version: metadata.app_version.clone(),
        files: ALLOWED_WORKSPACE_FILES
            .iter()
            .filter_map(|name| validated.get(*name).map(|bytes| (*name, bytes)))
            .map(|(name, bytes)| BackupPayloadFile {
                name: name.to_owned(),
                encoding: "base64".to_owned(),
                data: encode_base64(bytes),
            })
            .collect(),
    };
    let payload_bytes =
        serde_json::to_vec(&payload).map_err(|_| EnvelopeError::BackupInvalidPayload)?;
    if payload_bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(EnvelopeError::PayloadTooLarge);
    }

    let salt_text = encode_base64(salt);
    let iv_text = encode_base64(iv);
    let header = AuthenticatedHeader {
        format: BACKUP_FORMAT,
        version: BACKUP_VERSION,
        created_at: &metadata.created_at,
        app_version: &metadata.app_version,
        kdf: AuthenticatedKdf {
            algorithm: "scrypt",
            n: SCRYPT_N,
            r: SCRYPT_R,
            p: SCRYPT_P,
            salt: &salt_text,
        },
        cipher: AuthenticatedCipher {
            algorithm: "aes-256-gcm",
            iv: &iv_text,
        },
    };
    let aad = serde_json::to_vec(&header).map_err(|_| EnvelopeError::InvalidBackupFormat)?;
    let mut key = derive_key(password, salt)?;
    let combined = encrypt_payload(&key, iv, &payload_bytes, &aad);
    key.zeroize();
    let combined = combined?;
    let split_at = combined
        .len()
        .checked_sub(TAG_LENGTH)
        .ok_or(EnvelopeError::BackupAuthFailed)?;
    let (ciphertext, tag) = combined.split_at(split_at);

    let envelope = BackupEnvelope {
        format: BACKUP_FORMAT.to_owned(),
        version: BACKUP_VERSION,
        created_at: metadata.created_at.clone(),
        app_version: metadata.app_version.clone(),
        kdf: BackupKdf {
            algorithm: "scrypt".to_owned(),
            n: SCRYPT_N,
            r: SCRYPT_R,
            p: SCRYPT_P,
            salt: salt_text,
        },
        cipher: BackupCipher {
            algorithm: "aes-256-gcm".to_owned(),
            iv: iv_text,
            tag: encode_base64(tag),
        },
        payload: encode_base64(ciphertext),
    };
    let mut bytes =
        serde_json::to_vec(&envelope).map_err(|_| EnvelopeError::InvalidBackupFormat)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_BACKUP_BYTES {
        return Err(EnvelopeError::BackupTooLarge);
    }
    Ok(EncryptedBackup {
        bytes,
        metadata: metadata.clone(),
    })
}

pub fn decrypt_backup_files(
    bytes: &[u8],
    password: &str,
) -> Result<DecryptedBackup, EnvelopeError> {
    validate_backup_password(password)?;
    if bytes.is_empty() {
        return Err(EnvelopeError::EmptyBackup);
    }
    if bytes.len() > MAX_BACKUP_BYTES {
        return Err(EnvelopeError::BackupTooLarge);
    }
    let envelope: BackupEnvelope =
        serde_json::from_slice(bytes).map_err(|_| EnvelopeError::InvalidBackupFormat)?;
    if envelope.format != BACKUP_FORMAT || envelope.version != BACKUP_VERSION {
        return Err(EnvelopeError::UnsupportedBackupFormat);
    }
    if !validate_timestamp(&envelope.created_at) {
        return Err(EnvelopeError::InvalidBackupCreatedAt);
    }
    if envelope.app_version.encode_utf16().count() > 64 {
        return Err(EnvelopeError::InvalidBackupAppVersion);
    }
    if envelope.kdf.algorithm != "scrypt"
        || envelope.kdf.n != SCRYPT_N
        || envelope.kdf.r != SCRYPT_R
        || envelope.kdf.p != SCRYPT_P
    {
        return Err(EnvelopeError::InvalidBackupKdf);
    }
    if envelope.cipher.algorithm != "aes-256-gcm" {
        return Err(EnvelopeError::InvalidBackupCipher);
    }
    let salt = decode_strict_base64(&envelope.kdf.salt, false, Some(SALT_LENGTH), None)?;
    let iv = decode_strict_base64(&envelope.cipher.iv, false, Some(IV_LENGTH), None)?;
    let tag = decode_strict_base64(&envelope.cipher.tag, false, Some(TAG_LENGTH), None)?;
    let encrypted = decode_strict_base64(&envelope.payload, false, None, Some(MAX_PAYLOAD_BYTES))?;
    let salt: [u8; SALT_LENGTH] = fixed(&salt)?;
    let iv: [u8; IV_LENGTH] = fixed(&iv)?;
    let tag: [u8; TAG_LENGTH] = fixed(&tag)?;

    let salt_text = encode_base64(&salt);
    let iv_text = encode_base64(&iv);
    let header = AuthenticatedHeader {
        format: BACKUP_FORMAT,
        version: BACKUP_VERSION,
        created_at: &envelope.created_at,
        app_version: &envelope.app_version,
        kdf: AuthenticatedKdf {
            algorithm: "scrypt",
            n: SCRYPT_N,
            r: SCRYPT_R,
            p: SCRYPT_P,
            salt: &salt_text,
        },
        cipher: AuthenticatedCipher {
            algorithm: "aes-256-gcm",
            iv: &iv_text,
        },
    };
    let aad = serde_json::to_vec(&header).map_err(|_| EnvelopeError::InvalidBackupFormat)?;
    let mut key = derive_key(password, &salt)?;
    let plaintext = decrypt_payload(&key, &iv, &tag, &encrypted, &aad);
    key.zeroize();
    let plaintext = plaintext?;
    if plaintext.len() > MAX_PAYLOAD_BYTES {
        return Err(EnvelopeError::PayloadTooLarge);
    }

    let payload: BackupPayload =
        serde_json::from_slice(&plaintext).map_err(|_| EnvelopeError::BackupInvalidJson)?;
    if payload.format != PAYLOAD_FORMAT
        || payload.version != PAYLOAD_VERSION
        || payload.created_at != envelope.created_at
        || payload.app_version != envelope.app_version
    {
        return Err(EnvelopeError::BackupInvalidPayload);
    }
    let mut files = BTreeMap::new();
    for entry in payload.files {
        if !ALLOWED_WORKSPACE_FILES.contains(&entry.name.as_str()) {
            return Err(EnvelopeError::BackupForbiddenFile);
        }
        if files.contains_key(&entry.name) {
            return Err(EnvelopeError::BackupDuplicateFile);
        }
        if entry.encoding != "base64" {
            return Err(EnvelopeError::BackupUnsupportedEncoding);
        }
        let allow_empty = entry.name == "known-hosts";
        let max_bytes = max_file_bytes(&entry.name).ok_or(EnvelopeError::BackupForbiddenFile)?;
        let decoded = decode_strict_base64(&entry.data, allow_empty, None, Some(max_bytes))?;
        files.insert(entry.name, decoded);
    }
    let files = validate_workspace_files(&files, true)?;
    Ok(DecryptedBackup {
        files,
        metadata: BackupMetadata {
            created_at: envelope.created_at,
            app_version: envelope.app_version,
        },
    })
}

pub fn validate_workspace_files(
    files: &BTreeMap<String, Vec<u8>>,
    require_data: bool,
) -> Result<BTreeMap<String, Vec<u8>>, EnvelopeError> {
    let mut validated = BTreeMap::new();
    let mut total = 0_usize;
    for (name, bytes) in files {
        let limit = max_file_bytes(name).ok_or(EnvelopeError::BackupForbiddenFile)?;
        if bytes.len() > limit {
            return Err(EnvelopeError::WorkspaceTooLarge);
        }
        if name == "orbit-secret.key" && bytes.len() != KEY_LENGTH {
            return Err(EnvelopeError::BackupInvalidFile);
        }
        if name == "orbit-data.json" {
            validate_workspace_data(bytes)?;
        }
        total = total
            .checked_add(bytes.len())
            .ok_or(EnvelopeError::WorkspaceTooLarge)?;
        if total > MAX_SOURCE_TOTAL_BYTES {
            return Err(EnvelopeError::WorkspaceTooLarge);
        }
        validated.insert(name.clone(), bytes.clone());
    }
    if require_data && !validated.contains_key(REQUIRED_WORKSPACE_FILE) {
        return Err(EnvelopeError::BackupSourceMissing);
    }
    Ok(validated)
}

fn validate_workspace_data(bytes: &[u8]) -> Result<(), EnvelopeError> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| EnvelopeError::BackupInvalidFile)?;
    let object = value.as_object().ok_or(EnvelopeError::BackupInvalidFile)?;
    for key in [
        "machines",
        "groups",
        "commands",
        "batchTasks",
        "providers",
        "knowledge",
    ] {
        if let Some(value) = object.get(key)
            && !value.is_array()
        {
            return Err(EnvelopeError::BackupInvalidFile);
        }
    }
    Ok(())
}

fn normalize_metadata(metadata: Option<BackupMetadata>) -> Result<BackupMetadata, EnvelopeError> {
    let created_at = metadata
        .as_ref()
        .map(|value| value.created_at.clone())
        .unwrap_or_else(timestamp_now);
    if !validate_timestamp(&created_at) {
        return Err(EnvelopeError::InvalidBackupCreatedAt);
    }
    let app_version = metadata.map(|value| value.app_version).unwrap_or_default();
    let app_version = app_version.chars().take(64).collect();
    Ok(BackupMetadata {
        created_at,
        app_version,
    })
}

fn max_file_bytes(name: &str) -> Option<usize> {
    match name {
        "orbit-data.json" => Some(MAX_DATA_FILE_BYTES),
        "orbit-secret.key" => Some(MAX_SECRET_KEY_FILE_BYTES),
        "known-hosts" => Some(MAX_KNOWN_HOSTS_BYTES),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_files() -> BTreeMap<String, Vec<u8>> {
        let data = serde_json::json!({
            "schema": 1,
            "machines": [{"id": "m1", "name": "Node One"}],
            "groups": [],
            "commands": [],
            "batchTasks": [],
            "providers": [],
            "knowledge": []
        });
        BTreeMap::from([
            (
                "orbit-data.json".to_owned(),
                serde_json::to_vec(&data).expect("data"),
            ),
            ("orbit-secret.key".to_owned(), vec![7_u8; 32]),
            (
                "known-hosts".to_owned(),
                b"example.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITest\n".to_vec(),
            ),
        ])
    }

    #[test]
    fn node_backup_fixture_decrypts_and_deterministic_encryption_matches_byte_for_byte() {
        let metadata = BackupMetadata {
            created_at: "2026-12-27T12:00:00.000Z".to_owned(),
            app_version: "2.0.0".to_owned(),
        };
        let salt = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let iv = [17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28];
        let salt_text = encode_base64(&salt);
        let iv_text = encode_base64(&iv);
        let header = AuthenticatedHeader {
            format: BACKUP_FORMAT,
            version: BACKUP_VERSION,
            created_at: &metadata.created_at,
            app_version: &metadata.app_version,
            kdf: AuthenticatedKdf {
                algorithm: "scrypt",
                n: SCRYPT_N,
                r: SCRYPT_R,
                p: SCRYPT_P,
                salt: &salt_text,
            },
            cipher: AuthenticatedCipher {
                algorithm: "aes-256-gcm",
                iv: &iv_text,
            },
        };
        assert_eq!(
            serde_json::to_string(&header).expect("header"),
            "{\"format\":\"orbitdesk-encrypted-backup\",\"version\":1,\"createdAt\":\"2026-12-27T12:00:00.000Z\",\"appVersion\":\"2.0.0\",\"kdf\":{\"algorithm\":\"scrypt\",\"N\":16384,\"r\":8,\"p\":1,\"salt\":\"AQIDBAUGBwgJCgsMDQ4PEA==\"},\"cipher\":{\"algorithm\":\"aes-256-gcm\",\"iv\":\"ERITFBUWFxgZGhsc\"}}"
        );
        let key = derive_key("Backup-Pass-2026!", &salt).expect("key");
        assert_eq!(
            key,
            [
                0x6b, 0x8e, 0xa8, 0xd8, 0x22, 0x5e, 0xa6, 0xa5, 0x5b, 0xd3, 0x1a, 0xd6, 0x64, 0xef,
                0x97, 0xd4, 0x00, 0xef, 0xb0, 0x02, 0x21, 0x29, 0x54, 0xe7, 0x51, 0x49, 0x52, 0x4a,
                0x76, 0xe3, 0x25, 0xb0,
            ]
        );
        let fixture = include_bytes!("../tests/fixtures/backup-node-vector.bin");
        let decrypted = decrypt_backup_files(fixture, "Backup-Pass-2026!").expect("decrypt");
        assert_eq!(decrypted.metadata.created_at, "2026-12-27T12:00:00.000Z");
        assert_eq!(decrypted.metadata.app_version, "2.0.0");
        assert_eq!(decrypted.files, fixture_files());

        let encrypted =
            encrypt_with_material(&fixture_files(), "Backup-Pass-2026!", &metadata, &salt, &iv)
                .expect("encrypt");
        assert_eq!(encrypted.bytes, fixture);
    }

    #[test]
    fn wrong_password_tampering_and_validation_fail_closed() {
        let files = fixture_files();
        let encrypted = encrypt_backup_files(
            &files,
            "Backup-Pass-2026!",
            Some(BackupMetadata {
                created_at: "2026-12-27T12:00:00.000Z".to_owned(),
                app_version: "2.0.0".to_owned(),
            }),
        )
        .expect("encrypt");
        assert_eq!(
            decrypt_backup_files(&encrypted.bytes, "Wrong-Pass-2026!")
                .unwrap_err()
                .code(),
            "BACKUP_AUTH_FAILED"
        );
        let mut envelope: Value = serde_json::from_slice(&encrypted.bytes).expect("json");
        envelope["appVersion"] = Value::String("9.9.9".to_owned());
        let tampered = serde_json::to_vec(&envelope).expect("json");
        assert_eq!(
            decrypt_backup_files(&tampered, "Backup-Pass-2026!")
                .unwrap_err()
                .code(),
            "BACKUP_AUTH_FAILED"
        );
        assert_eq!(
            decrypt_backup_files(b"not-json", "Backup-Pass-2026!")
                .unwrap_err()
                .code(),
            "INVALID_BACKUP_FORMAT"
        );
        assert_eq!(
            encrypt_backup_files(&files, "short", None)
                .unwrap_err()
                .code(),
            "INVALID_BACKUP_PASSWORD"
        );
        let mut invalid_json = files.clone();
        invalid_json.insert("orbit-data.json".to_owned(), b"[]".to_vec());
        assert_eq!(
            encrypt_backup_files(&invalid_json, "Backup-Pass-2026!", None)
                .unwrap_err()
                .code(),
            "BACKUP_INVALID_CONTENT"
        );
        let mut extra_file = files.clone();
        extra_file.insert("../escape".to_owned(), vec![1]);
        assert_eq!(
            encrypt_backup_files(&extra_file, "Backup-Pass-2026!", None)
                .unwrap_err()
                .code(),
            "BACKUP_INVALID_CONTENT"
        );
        let mut missing_data = files.clone();
        missing_data.remove("orbit-data.json");
        assert_eq!(
            encrypt_backup_files(&missing_data, "Backup-Pass-2026!", None)
                .unwrap_err()
                .code(),
            "BACKUP_SOURCE_MISSING"
        );
        let mut wrong_key_size = files;
        wrong_key_size.insert("orbit-secret.key".to_owned(), vec![1; 31]);
        assert_eq!(
            encrypt_backup_files(&wrong_key_size, "Backup-Pass-2026!", None)
                .unwrap_err()
                .code(),
            "BACKUP_INVALID_CONTENT"
        );
    }
}
