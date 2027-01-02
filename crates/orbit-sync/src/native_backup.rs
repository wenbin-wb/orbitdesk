use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use zeroize::Zeroize as _;

use crate::backup::{
    BackupCipher, BackupKdf, BackupMetadata, EncryptedBackup, MAX_BACKUP_BYTES, MAX_PAYLOAD_BYTES,
};
use crate::envelope::{
    EnvelopeError, IV_LENGTH, KEY_LENGTH, SALT_LENGTH, SCRYPT_N, SCRYPT_P, SCRYPT_R, TAG_LENGTH,
    decode_strict_base64, decrypt_payload, derive_key, encode_base64, encrypt_payload, fill_random,
    fixed, timestamp_now, validate_backup_password, validate_timestamp,
};

pub const NATIVE_BACKUP_FORMAT: &str = "orbitdesk-native-backup";
pub const NATIVE_BACKUP_VERSION: u32 = 1;
pub const NATIVE_PAYLOAD_FORMAT: &str = "orbitdesk-native-workspace-payload";
pub const NATIVE_PAYLOAD_VERSION: u32 = 1;
pub const MAX_NATIVE_DATABASE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_NATIVE_KNOWN_HOSTS_BYTES: usize = 4 * 1024 * 1024;
const INTEGRITY_ALGORITHM: &str = "sha256";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeBackupData {
    pub database: Vec<u8>,
    pub key_file: Option<Vec<u8>>,
    pub known_hosts: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeBackupInspection {
    pub size_bytes: usize,
    pub payload_bytes: usize,
    pub created_at: String,
    pub app_version: String,
    pub sha256: String,
    pub integrity_verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeBackupEnvelope {
    format: String,
    version: u32,
    created_at: String,
    app_version: String,
    kdf: BackupKdf,
    cipher: BackupCipher,
    payload: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    integrity: Option<NativeBackupIntegrity>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeBackupIntegrity {
    algorithm: String,
    sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeBackupPayload {
    format: String,
    version: u32,
    created_at: String,
    app_version: String,
    database: String,
    key_file: Option<String>,
    known_hosts: Option<String>,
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

pub fn encrypt_native_backup(
    data: &NativeBackupData,
    password: &str,
    metadata: Option<BackupMetadata>,
) -> Result<EncryptedBackup, EnvelopeError> {
    validate_backup_password(password)?;
    let metadata = normalize_metadata(metadata)?;
    validate_native_data(data)?;
    let mut salt = [0_u8; SALT_LENGTH];
    let mut iv = [0_u8; IV_LENGTH];
    fill_random(&mut salt)?;
    fill_random(&mut iv)?;
    encrypt_with_material(data, password, &metadata, &salt, &iv)
}

fn encrypt_with_material(
    data: &NativeBackupData,
    password: &str,
    metadata: &BackupMetadata,
    salt: &[u8; SALT_LENGTH],
    iv: &[u8; IV_LENGTH],
) -> Result<EncryptedBackup, EnvelopeError> {
    let mut payload = NativeBackupPayload {
        format: NATIVE_PAYLOAD_FORMAT.to_owned(),
        version: NATIVE_PAYLOAD_VERSION,
        created_at: metadata.created_at.clone(),
        app_version: metadata.app_version.clone(),
        database: encode_base64(&data.database),
        key_file: data.key_file.as_deref().map(encode_base64),
        known_hosts: data.known_hosts.as_deref().map(encode_base64),
    };
    let mut payload_bytes =
        serde_json::to_vec(&payload).map_err(|_| EnvelopeError::BackupInvalidPayload)?;
    payload.database.zeroize();
    if let Some(value) = payload.key_file.as_mut() {
        value.zeroize();
    }
    if let Some(value) = payload.known_hosts.as_mut() {
        value.zeroize();
    }
    if payload_bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(EnvelopeError::PayloadTooLarge);
    }

    let salt_text = encode_base64(salt);
    let iv_text = encode_base64(iv);
    let header = AuthenticatedHeader {
        format: NATIVE_BACKUP_FORMAT,
        version: NATIVE_BACKUP_VERSION,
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
    payload_bytes.zeroize();
    let combined = combined?;
    let split_at = combined
        .len()
        .checked_sub(TAG_LENGTH)
        .ok_or(EnvelopeError::BackupAuthFailed)?;
    let (ciphertext, tag) = combined.split_at(split_at);

    let mut envelope = NativeBackupEnvelope {
        format: NATIVE_BACKUP_FORMAT.to_owned(),
        version: NATIVE_BACKUP_VERSION,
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
        integrity: None,
    };
    let sha256 = backup_envelope_digest(&envelope)?;
    envelope.integrity = Some(NativeBackupIntegrity {
        algorithm: INTEGRITY_ALGORITHM.to_owned(),
        sha256,
    });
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

pub fn decrypt_native_backup(
    bytes: &[u8],
    password: &str,
) -> Result<NativeBackupData, EnvelopeError> {
    validate_backup_password(password)?;
    let validated = validate_native_envelope(bytes)?;
    let envelope = &validated.envelope;
    let iv = validated.iv;
    let tag = validated.tag;
    let encrypted = validated.encrypted;
    let mut key = derive_key(password, &validated.salt)?;
    let plaintext = decrypt_payload(&key, &iv, &tag, &encrypted, &validated.aad);
    key.zeroize();
    let mut plaintext = plaintext?;
    if plaintext.len() > MAX_PAYLOAD_BYTES {
        plaintext.zeroize();
        return Err(EnvelopeError::PayloadTooLarge);
    }

    let payload: NativeBackupPayload = match serde_json::from_slice(&plaintext) {
        Ok(payload) => payload,
        Err(_) => {
            plaintext.zeroize();
            return Err(EnvelopeError::BackupInvalidJson);
        }
    };
    plaintext.zeroize();
    if payload.format != NATIVE_PAYLOAD_FORMAT
        || payload.version != NATIVE_PAYLOAD_VERSION
        || payload.created_at != envelope.created_at
        || payload.app_version != envelope.app_version
    {
        return Err(EnvelopeError::BackupInvalidPayload);
    }
    let database = decode_strict_base64(
        &payload.database,
        false,
        None,
        Some(MAX_NATIVE_DATABASE_BYTES),
    )?;
    let key_file = payload
        .key_file
        .as_deref()
        .map(|encoded| decode_strict_base64(encoded, false, Some(KEY_LENGTH), None))
        .transpose()?;
    let known_hosts = payload
        .known_hosts
        .as_deref()
        .map(|encoded| {
            decode_strict_base64(encoded, true, None, Some(MAX_NATIVE_KNOWN_HOSTS_BYTES))
        })
        .transpose()?;
    let data = NativeBackupData {
        database,
        key_file,
        known_hosts,
    };
    validate_native_data(&data)?;
    Ok(data)
}

pub fn validate_native_backup(bytes: &[u8]) -> Result<NativeBackupInspection, EnvelopeError> {
    let validated = validate_native_envelope(bytes)?;
    Ok(NativeBackupInspection {
        size_bytes: bytes.len(),
        payload_bytes: validated.encrypted.len(),
        created_at: validated.envelope.created_at,
        app_version: validated.envelope.app_version,
        sha256: validated.sha256,
        integrity_verified: validated.integrity_verified,
    })
}

struct ValidatedNativeEnvelope {
    envelope: NativeBackupEnvelope,
    salt: [u8; SALT_LENGTH],
    iv: [u8; IV_LENGTH],
    tag: [u8; TAG_LENGTH],
    encrypted: Vec<u8>,
    aad: Vec<u8>,
    sha256: String,
    integrity_verified: bool,
}

fn validate_native_envelope(bytes: &[u8]) -> Result<ValidatedNativeEnvelope, EnvelopeError> {
    if bytes.is_empty() {
        return Err(EnvelopeError::EmptyBackup);
    }
    if bytes.len() > MAX_BACKUP_BYTES {
        return Err(EnvelopeError::BackupTooLarge);
    }
    let envelope: NativeBackupEnvelope =
        serde_json::from_slice(bytes).map_err(|_| EnvelopeError::InvalidBackupFormat)?;
    if envelope.format != NATIVE_BACKUP_FORMAT || envelope.version != NATIVE_BACKUP_VERSION {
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
    if encrypted.is_empty() {
        return Err(EnvelopeError::BackupInvalidPayload);
    }
    let salt: [u8; SALT_LENGTH] = fixed(&salt)?;
    let iv: [u8; IV_LENGTH] = fixed(&iv)?;
    let tag: [u8; TAG_LENGTH] = fixed(&tag)?;
    let sha256 = backup_envelope_digest(&envelope)?;
    let integrity_verified = match envelope.integrity.as_ref() {
        Some(integrity) => {
            if integrity.algorithm != INTEGRITY_ALGORITHM
                || integrity.sha256.len() != 64
                || !integrity
                    .sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            {
                return Err(EnvelopeError::InvalidBackupIntegrity);
            }
            if integrity.sha256 != sha256 {
                return Err(EnvelopeError::BackupIntegrityFailed);
            }
            true
        }
        None => false,
    };

    let salt_text = encode_base64(&salt);
    let iv_text = encode_base64(&iv);
    let header = AuthenticatedHeader {
        format: NATIVE_BACKUP_FORMAT,
        version: NATIVE_BACKUP_VERSION,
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
    Ok(ValidatedNativeEnvelope {
        envelope,
        salt,
        iv,
        tag,
        encrypted,
        aad,
        sha256,
        integrity_verified,
    })
}

fn backup_envelope_digest(envelope: &NativeBackupEnvelope) -> Result<String, EnvelopeError> {
    let unsigned = NativeBackupEnvelope {
        integrity: None,
        ..envelope.clone()
    };
    let canonical =
        serde_json::to_vec(&unsigned).map_err(|_| EnvelopeError::InvalidBackupFormat)?;
    Ok(hex_lower(&Sha256::digest(&canonical)))
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(char::from(HEX[usize::from(byte >> 4)]));
        output.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    output
}

fn validate_native_data(data: &NativeBackupData) -> Result<(), EnvelopeError> {
    if data.database.is_empty() || data.database.len() > MAX_NATIVE_DATABASE_BYTES {
        return Err(EnvelopeError::BackupInvalidFile);
    }
    if data
        .key_file
        .as_ref()
        .is_some_and(|bytes| bytes.len() != KEY_LENGTH)
    {
        return Err(EnvelopeError::BackupInvalidFile);
    }
    if data
        .known_hosts
        .as_ref()
        .is_some_and(|bytes| bytes.len() > MAX_NATIVE_KNOWN_HOSTS_BYTES)
    {
        return Err(EnvelopeError::WorkspaceTooLarge);
    }
    let total = data
        .database
        .len()
        .saturating_add(data.key_file.as_ref().map_or(0, Vec::len))
        .saturating_add(data.known_hosts.as_ref().map_or(0, Vec::len));
    if total > MAX_NATIVE_DATABASE_BYTES + MAX_NATIVE_KNOWN_HOSTS_BYTES + KEY_LENGTH {
        return Err(EnvelopeError::WorkspaceTooLarge);
    }
    Ok(())
}

fn normalize_metadata(metadata: Option<BackupMetadata>) -> Result<BackupMetadata, EnvelopeError> {
    let metadata = metadata.unwrap_or_else(|| BackupMetadata {
        created_at: timestamp_now(),
        app_version: String::new(),
    });
    if !validate_timestamp(&metadata.created_at) {
        return Err(EnvelopeError::InvalidBackupCreatedAt);
    }
    if metadata.app_version.encode_utf16().count() > 64 {
        return Err(EnvelopeError::InvalidBackupAppVersion);
    }
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> NativeBackupData {
        NativeBackupData {
            database: b"sqlite snapshot bytes".to_vec(),
            key_file: Some(vec![7_u8; KEY_LENGTH]),
            known_hosts: Some(b"example.internal ssh-ed25519 AAAA\n".to_vec()),
        }
    }

    #[test]
    fn native_backup_roundtrips_and_rejects_wrong_password_or_tampering() {
        let data = sample();
        let encrypted = encrypt_native_backup(&data, "correct-horse", None).expect("encrypt");
        let envelope: NativeBackupEnvelope =
            serde_json::from_slice(&encrypted.bytes).expect("envelope");
        assert_eq!(envelope.format, NATIVE_BACKUP_FORMAT);
        assert!(envelope.integrity.is_some());
        let inspected = validate_native_backup(&encrypted.bytes).expect("validate structure");
        assert!(inspected.integrity_verified);
        assert_eq!(inspected.sha256.len(), 64);
        assert_eq!(
            decrypt_native_backup(&encrypted.bytes, "correct-horse").expect("decrypt"),
            data
        );
        assert_eq!(
            decrypt_native_backup(&encrypted.bytes, "wrong-password").expect_err("wrong password"),
            EnvelopeError::BackupAuthFailed
        );
        let mut tampered = encrypted.bytes.clone();
        let index = tampered.len() / 2;
        tampered[index] ^= 1;
        assert!(decrypt_native_backup(&tampered, "correct-horse").is_err());
        let mut tampered_json: NativeBackupEnvelope =
            serde_json::from_slice(&encrypted.bytes).expect("envelope");
        tampered_json.app_version.push_str("-tampered");
        let tampered_json = serde_json::to_vec(&tampered_json).expect("tampered json");
        assert_eq!(
            validate_native_backup(&tampered_json).expect_err("tampered digest"),
            EnvelopeError::BackupIntegrityFailed
        );
    }

    #[test]
    fn native_backup_validation_accepts_legacy_envelopes_without_integrity() {
        let data = sample();
        let encrypted = encrypt_native_backup(&data, "correct-horse", None).expect("encrypt");
        let mut envelope: NativeBackupEnvelope =
            serde_json::from_slice(&encrypted.bytes).expect("envelope");
        envelope.integrity = None;
        let legacy = serde_json::to_vec(&envelope).expect("legacy bytes");

        let inspected = validate_native_backup(&legacy).expect("legacy remains structurally valid");
        assert!(!inspected.integrity_verified);
        assert_eq!(
            decrypt_native_backup(&legacy, "correct-horse").expect("legacy decrypt"),
            data
        );
        assert_eq!(
            validate_native_backup(b"not-json")
                .expect_err("invalid json")
                .code(),
            "INVALID_BACKUP_FORMAT"
        );
    }

    #[test]
    fn native_backup_validates_file_shapes_before_encryption() {
        let mut invalid = sample();
        invalid.database.clear();
        assert_eq!(
            encrypt_native_backup(&invalid, "correct-horse", None).expect_err("empty database"),
            EnvelopeError::BackupInvalidFile
        );
        invalid = sample();
        invalid.key_file = Some(vec![1; 3]);
        assert_eq!(
            encrypt_native_backup(&invalid, "correct-horse", None).expect_err("short key"),
            EnvelopeError::BackupInvalidFile
        );
    }
}
