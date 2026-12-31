use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroize as _;

use crate::envelope::{
    EnvelopeError, IV_LENGTH, SALT_LENGTH, SCRYPT_N, SCRYPT_P, SCRYPT_R, TAG_LENGTH,
    decode_strict_base64, decrypt_payload, derive_key, encode_base64, encrypt_payload, fill_random,
    fixed, timestamp_now, validate_sync_passphrase,
};

pub const ENVELOPE_FORMAT: &str = "orbitdesk-github-sync";
pub const ENVELOPE_VERSION: u32 = 1;
pub const SYNC_PAYLOAD_FORMAT: &str = "orbitdesk-sync-payload";
pub const SYNC_PAYLOAD_VERSION: u32 = 1;
pub const MAX_SYNC_FILE_BYTES: usize = 48 * 1024 * 1024;
const AAD: &[u8] = b"orbitdesk-github-sync:1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncEnvelope {
    pub format: String,
    pub version: u32,
    pub created_at: String,
    pub kdf: SyncKdf,
    pub cipher: SyncCipher,
    pub payload: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncKdf {
    pub algorithm: String,
    #[serde(rename = "N")]
    pub n: u32,
    pub r: u32,
    pub p: u32,
    pub salt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncCipher {
    pub algorithm: String,
    pub iv: String,
    pub tag: String,
}

pub fn encrypt_sync_payload(
    payload: &Value,
    passphrase: &str,
) -> Result<SyncEnvelope, EnvelopeError> {
    validate_sync_passphrase(passphrase)?;
    let mut salt = [0_u8; SALT_LENGTH];
    let mut iv = [0_u8; IV_LENGTH];
    fill_random(&mut salt)?;
    fill_random(&mut iv)?;
    encrypt_with_material(payload, passphrase, &timestamp_now(), &salt, &iv)
}

fn encrypt_with_material(
    payload: &Value,
    passphrase: &str,
    created_at: &str,
    salt: &[u8; SALT_LENGTH],
    iv: &[u8; IV_LENGTH],
) -> Result<SyncEnvelope, EnvelopeError> {
    validate_sync_passphrase(passphrase)?;
    let plaintext = serde_json::to_vec(payload).map_err(|_| EnvelopeError::InvalidSyncPayload)?;
    if plaintext.len() > MAX_SYNC_FILE_BYTES {
        return Err(EnvelopeError::SyncFileTooLarge);
    }
    let mut key = derive_key(passphrase, salt)?;
    let encrypted = encrypt_payload(&key, iv, &plaintext, AAD);
    key.zeroize();
    let encrypted = encrypted.map_err(|_| EnvelopeError::SyncDecryptFailed)?;
    let split_at = encrypted
        .len()
        .checked_sub(TAG_LENGTH)
        .ok_or(EnvelopeError::SyncDecryptFailed)?;
    let (ciphertext, tag) = encrypted.split_at(split_at);
    let envelope = SyncEnvelope {
        format: ENVELOPE_FORMAT.to_owned(),
        version: ENVELOPE_VERSION,
        created_at: created_at.to_owned(),
        kdf: SyncKdf {
            algorithm: "scrypt".to_owned(),
            n: SCRYPT_N,
            r: SCRYPT_R,
            p: SCRYPT_P,
            salt: encode_base64(salt),
        },
        cipher: SyncCipher {
            algorithm: "aes-256-gcm".to_owned(),
            iv: encode_base64(iv),
            tag: encode_base64(tag),
        },
        payload: encode_base64(ciphertext),
    };
    let serialized = serde_json::to_vec(&envelope).map_err(|_| EnvelopeError::InvalidSyncFile)?;
    if serialized.len() > MAX_SYNC_FILE_BYTES {
        return Err(EnvelopeError::SyncFileTooLarge);
    }
    Ok(envelope)
}

pub fn decrypt_sync_payload(
    envelope: &SyncEnvelope,
    passphrase: &str,
) -> Result<Value, EnvelopeError> {
    validate_sync_passphrase(passphrase)?;
    if envelope.format != ENVELOPE_FORMAT || envelope.version != ENVELOPE_VERSION {
        return Err(EnvelopeError::InvalidSyncFile);
    }
    if envelope.kdf.algorithm != "scrypt" || envelope.cipher.algorithm != "aes-256-gcm" {
        return Err(EnvelopeError::UnsupportedSyncCipher);
    }
    let salt = decode_strict_base64(&envelope.kdf.salt, false, Some(SALT_LENGTH), None)
        .map_err(|_| EnvelopeError::InvalidSyncFile)?;
    let iv = decode_strict_base64(&envelope.cipher.iv, false, Some(IV_LENGTH), None)
        .map_err(|_| EnvelopeError::InvalidSyncFile)?;
    let tag = decode_strict_base64(&envelope.cipher.tag, false, Some(TAG_LENGTH), None)
        .map_err(|_| EnvelopeError::InvalidSyncFile)?;
    let encrypted = decode_strict_base64(&envelope.payload, false, None, Some(MAX_SYNC_FILE_BYTES))
        .map_err(|error| match error {
            EnvelopeError::BackupTooLarge => EnvelopeError::SyncFileTooLarge,
            _ => EnvelopeError::InvalidSyncFile,
        })?;
    if encrypted.is_empty() {
        return Err(EnvelopeError::IncompleteSyncEnvelope);
    }
    let salt: [u8; SALT_LENGTH] = fixed(&salt).map_err(|_| EnvelopeError::InvalidSyncFile)?;
    let iv: [u8; IV_LENGTH] = fixed(&iv).map_err(|_| EnvelopeError::InvalidSyncFile)?;
    let tag: [u8; TAG_LENGTH] = fixed(&tag).map_err(|_| EnvelopeError::InvalidSyncFile)?;

    let mut key = derive_key(passphrase, &salt)?;
    let plaintext = decrypt_payload(&key, &iv, &tag, &encrypted, AAD);
    key.zeroize();
    let plaintext = plaintext.map_err(|_| EnvelopeError::SyncDecryptFailed)?;
    let parsed: Value =
        serde_json::from_slice(&plaintext).map_err(|_| EnvelopeError::SyncDecryptFailed)?;
    let object = parsed
        .as_object()
        .ok_or(EnvelopeError::InvalidSyncPayload)?;
    if object.get("format").and_then(Value::as_str) != Some(SYNC_PAYLOAD_FORMAT)
        || object.get("version").and_then(Value::as_u64) != Some(u64::from(SYNC_PAYLOAD_VERSION))
        || !object.get("data").is_some_and(Value::is_object)
    {
        return Err(EnvelopeError::InvalidSyncPayload);
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_payload() -> Value {
        serde_json::json!({
            "format": SYNC_PAYLOAD_FORMAT,
            "version": SYNC_PAYLOAD_VERSION,
            "generatedAt": 1_766_832_000_000_i64,
            "scopes": {"machines": true, "credentials": false},
            "data": {"machines": [{"id": "m1", "name": "Node One"}]}
        })
    }

    #[test]
    fn node_sync_fixture_decrypts_and_deterministic_encryption_matches() {
        let fixture_text =
            include_str!("../tests/fixtures/sync-node-vector.json").trim_end_matches('\n');
        let fixture: SyncEnvelope = serde_json::from_str(fixture_text).expect("fixture");
        let payload = decrypt_sync_payload(&fixture, "sync-pass-123").expect("decrypt");
        assert_eq!(payload, fixture_payload());

        let created_at = "2026-12-31T01:58:47.121Z";
        let salt = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let iv = [17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28];
        let encrypted =
            encrypt_with_material(&fixture_payload(), "sync-pass-123", created_at, &salt, &iv)
                .expect("encrypt");
        assert_eq!(
            serde_json::to_string(&encrypted).expect("json"),
            fixture_text
        );
    }

    #[test]
    fn wrong_passphrase_bad_payload_and_tampering_are_rejected() {
        let envelope = encrypt_sync_payload(&fixture_payload(), "sync-pass-123").expect("encrypt");
        assert_eq!(
            decrypt_sync_payload(&envelope, "wrong-pass-123")
                .unwrap_err()
                .code(),
            "SYNC_DECRYPT_FAILED"
        );
        assert_eq!(
            encrypt_sync_payload(&fixture_payload(), "short")
                .unwrap_err()
                .code(),
            "INVALID_SYNC_PASSPHRASE"
        );
        let mut tampered = envelope;
        tampered.payload = format!("{}AAAA", &tampered.payload[..tampered.payload.len() - 4]);
        assert_eq!(
            decrypt_sync_payload(&tampered, "sync-pass-123")
                .unwrap_err()
                .code(),
            "SYNC_DECRYPT_FAILED"
        );

        let bad_payload = serde_json::json!({"format": "wrong"});
        let bad_envelope =
            encrypt_sync_payload(&bad_payload, "sync-pass-123").expect("encrypt bad payload");
        assert_eq!(
            decrypt_sync_payload(&bad_envelope, "sync-pass-123")
                .unwrap_err()
                .code(),
            "INVALID_SYNC_PAYLOAD"
        );

        let mut wrong_format = bad_envelope;
        wrong_format.format = "other".to_owned();
        assert_eq!(
            decrypt_sync_payload(&wrong_format, "sync-pass-123")
                .unwrap_err()
                .code(),
            "INVALID_SYNC_FILE"
        );
        let mut wrong_cipher = SyncEnvelope {
            format: ENVELOPE_FORMAT.to_owned(),
            version: ENVELOPE_VERSION,
            created_at: "2026-12-31T01:58:47.121Z".to_owned(),
            kdf: SyncKdf {
                algorithm: "scrypt".to_owned(),
                n: SCRYPT_N,
                r: SCRYPT_R,
                p: SCRYPT_P,
                salt: encode_base64(&[1; 16]),
            },
            cipher: SyncCipher {
                algorithm: "aes-256-gcm".to_owned(),
                iv: encode_base64(&[2; 12]),
                tag: encode_base64(&[3; 16]),
            },
            payload: encode_base64(b"not-empty"),
        };
        wrong_cipher.cipher.algorithm = "aes-128-gcm".to_owned();
        assert_eq!(
            decrypt_sync_payload(&wrong_cipher, "sync-pass-123")
                .unwrap_err()
                .code(),
            "INVALID_SYNC_FILE"
        );
        wrong_cipher.cipher.algorithm = "aes-256-gcm".to_owned();
        wrong_cipher.cipher.tag = encode_base64(&[3; 15]);
        assert_eq!(
            decrypt_sync_payload(&wrong_cipher, "sync-pass-123")
                .unwrap_err()
                .code(),
            "INVALID_SYNC_FILE"
        );
    }
}
