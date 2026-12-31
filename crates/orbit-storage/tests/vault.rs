use std::fs;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use orbit_storage::vault::{
    DATA_KEY_LENGTH, DataKey, PasswordVerification, SCRYPT_N, SCRYPT_P, SCRYPT_R, SecretCodec,
    VaultEnvelope, ensure_key_file, hash_password_scrypt, hydrate_workspace_secrets, read_key_file,
    remove_key_file, rewrap_vault, seal_workspace_secrets, verify_password_hash,
    write_key_file_atomic,
};
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/vault-node-vectors.json")).expect("fixture")
}

fn fixture_data_key(fixture: &Value) -> DataKey {
    let bytes = hex::decode(fixture["dataKeyHex"].as_str().expect("data key")).expect("hex");
    DataKey::from_slice(&bytes).expect("data key")
}

#[test]
fn node_vectors_are_compatible_for_hashes_secrets_and_vault() {
    let fixture = fixture();
    let password = fixture["password"].as_str().expect("password");
    let stored_hash = fixture["passwordHash"].as_str().expect("password hash");

    assert_eq!(
        verify_password_hash(password, stored_hash),
        PasswordVerification {
            ok: true,
            legacy: false
        }
    );
    assert!(!verify_password_hash("WrongPass12", stored_hash).ok);
    assert_eq!(
        verify_password_hash(
            password,
            fixture["legacyPasswordSha256"]
                .as_str()
                .expect("legacy hash")
        ),
        PasswordVerification {
            ok: true,
            legacy: true
        }
    );

    let data_key = fixture_data_key(&fixture);
    let codec = SecretCodec::new(data_key.clone());
    assert_eq!(
        codec
            .decrypt(
                fixture["secretCiphertextBase64"]
                    .as_str()
                    .expect("secret ciphertext")
            )
            .expect("decrypt"),
        fixture["secretPlaintext"].as_str().expect("plaintext")
    );

    let envelope: VaultEnvelope = serde_json::from_value(fixture["vault"].clone()).expect("vault");
    assert_eq!(
        envelope
            .unwrap(fixture["vaultPassword"].as_str().expect("vault password"))
            .expect("unwrap"),
        data_key
    );
    assert_eq!(
        envelope
            .unwrap("WrongPass12")
            .expect_err("wrong password")
            .code(),
        "VAULT_AUTH_FAILED"
    );
}

#[test]
fn secret_codec_roundtrips_randomizes_and_rejects_tampering() {
    let key = DataKey::from_slice(&[7_u8; DATA_KEY_LENGTH]).expect("key");
    let codec = SecretCodec::new(key);
    let first = codec.encrypt("same-secret-中文").expect("encrypt");
    let second = codec.encrypt("same-secret-中文").expect("encrypt");
    assert_ne!(first, second);
    assert_eq!(codec.decrypt(&first).expect("decrypt"), "same-secret-中文");
    assert_eq!(codec.decrypt(&second).expect("decrypt"), "same-secret-中文");

    let mut bytes = STANDARD.decode(&first).expect("base64");
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    assert_eq!(
        codec
            .decrypt(&STANDARD.encode(bytes))
            .expect_err("tampered")
            .code(),
        "VAULT_AUTH_FAILED"
    );
    assert_eq!(
        codec.decrypt("AAAA").expect_err("short").code(),
        "VAULT_INVALID_CIPHERTEXT"
    );
    assert_eq!(
        codec.decrypt("not base64!").expect_err("invalid").code(),
        "VAULT_INVALID_FORMAT"
    );
    assert!(codec.encrypt("").expect("empty").len() > 28);
    assert_eq!(
        codec
            .decrypt(&codec.encrypt("").expect("empty"))
            .expect("empty"),
        ""
    );
}

#[test]
fn password_hashes_validate_shape_and_reject_corruption() {
    assert_eq!(
        verify_password_hash("anything", ""),
        PasswordVerification::default()
    );
    for invalid in [
        "scrypt$onlytwo",
        "scrypt$00$00",
        "scrypt$zz$00",
        "scrypt$0000000000000000$00",
        "scrypt$0000000000000000$000000000000000000000000000000000",
        "not-a-hash",
        &"0".repeat(63),
    ] {
        assert!(
            !verify_password_hash("password", invalid).ok,
            "accepted invalid hash: {invalid}"
        );
    }

    let hash = hash_password_scrypt("VaultPass12").expect("hash");
    assert!(hash.starts_with("scrypt$"));
    assert!(verify_password_hash("VaultPass12", &hash).ok);
    assert!(!verify_password_hash("VaultPass13", &hash).ok);
    let mut parts = hash.split('$');
    let _prefix = parts.next();
    let uppercase_fields = format!(
        "scrypt${}${}",
        parts.next().expect("salt").to_uppercase(),
        parts.next().expect("hash").to_uppercase()
    );
    assert!(verify_password_hash("VaultPass12", &uppercase_fields).ok);
    assert!(!verify_password_hash("VaultPass12", &hash.replacen("scrypt$", "other$", 1)).ok);
}

#[test]
fn vault_metadata_validation_rejects_bad_parameters_and_authenticated_tampering() {
    let fixture = fixture();
    let valid: VaultEnvelope = serde_json::from_value(fixture["vault"].clone()).expect("vault");
    assert!(valid.is_valid_format());

    let mut wrong_version = valid.clone();
    wrong_version.version = 2;
    assert_eq!(
        wrong_version.validate_format().unwrap_err().code(),
        "VAULT_INVALID_FORMAT"
    );

    let mut wrong_params = valid.clone();
    wrong_params.n = SCRYPT_N * 2;
    assert_eq!(
        wrong_params.r, SCRYPT_R,
        "fixture must exercise the expected scrypt parameters"
    );
    assert_eq!(wrong_params.p, SCRYPT_P);
    assert!(!wrong_params.is_valid_format());

    let mut bad_salt = valid.clone();
    bad_salt.salt = "zz".repeat(16);
    assert!(!bad_salt.is_valid_format());

    let mut bad_key = valid.clone();
    bad_key.wrapped_key = "AAAA".to_owned();
    assert!(!bad_key.is_valid_format());

    let mut tampered = valid;
    let mut bytes = STANDARD.decode(&tampered.wrapped_key).expect("base64");
    let last = bytes.len() - 1;
    bytes[last] ^= 0x80;
    tampered.wrapped_key = STANDARD.encode(bytes);
    assert!(tampered.is_valid_format());
    assert_eq!(
        tampered
            .unwrap(fixture["vaultPassword"].as_str().expect("password"))
            .expect_err("tampered")
            .code(),
        "VAULT_AUTH_FAILED"
    );
}

#[test]
fn vault_password_rotation_rewraps_the_same_data_key() {
    let fixture = fixture();
    let original: VaultEnvelope = serde_json::from_value(fixture["vault"].clone()).expect("vault");
    let rotated = rewrap_vault(
        &original,
        fixture["vaultPassword"].as_str().expect("old password"),
        "NewVaultPass34",
    )
    .expect("rewrap");
    assert_ne!(rotated.salt, original.salt);
    assert_ne!(rotated.wrapped_key, original.wrapped_key);
    assert_eq!(
        rotated.unwrap("NewVaultPass34").expect("new password"),
        fixture_data_key(&fixture)
    );
    assert_eq!(
        rotated
            .unwrap(fixture["vaultPassword"].as_str().expect("old password"))
            .expect_err("old password")
            .code(),
        "VAULT_AUTH_FAILED"
    );
}

#[test]
fn key_file_roundtrips_with_owner_only_permissions_and_rejects_corruption() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("orbit-secret.key");
    assert!(read_key_file(&path).expect("missing").is_none());

    let key = ensure_key_file(&path).expect("ensure");
    assert_eq!(read_key_file(&path).expect("read").expect("key"), key);
    assert_eq!(fs::metadata(&path).expect("metadata").len(), 32);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            fs::metadata(&path).expect("metadata").permissions().mode() & 0o777,
            0o600
        );
    }

    let replacement = DataKey::from_slice(&[9_u8; DATA_KEY_LENGTH]).expect("key");
    write_key_file_atomic(&path, &replacement).expect("replace");
    assert_eq!(
        read_key_file(&path).expect("read").expect("key"),
        replacement
    );

    fs::write(&path, b"too-short").expect("corrupt");
    assert_eq!(
        read_key_file(&path).expect_err("invalid length").code(),
        "VAULT_KEY_FILE_INVALID"
    );

    assert!(remove_key_file(&path).expect("remove"));
    assert!(!path.exists());
    assert!(!remove_key_file(&path).expect("already removed"));
}

#[cfg(unix)]
#[test]
fn key_file_overwrite_and_symlink_safety() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().expect("tempdir");
    let path = directory.path().join("orbit-secret.key");
    let hard_link = directory.path().join("key-copy");
    let key = ensure_key_file(&path).expect("ensure");
    fs::hard_link(&path, &hard_link).expect("hard link");
    assert!(remove_key_file(&path).expect("remove"));
    let overwritten = fs::read(&hard_link).expect("read link");
    assert_eq!(overwritten.len(), DATA_KEY_LENGTH);
    assert_ne!(overwritten.as_slice(), key.as_bytes().as_slice());

    let target = directory.path().join("target");
    fs::write(&target, [1_u8; DATA_KEY_LENGTH]).expect("target");
    let link = directory.path().join("linked-key");
    symlink(&target, &link).expect("symlink");
    assert_eq!(
        read_key_file(&link).expect_err("symlink read").code(),
        "VAULT_KEY_FILE_UNSAFE"
    );
    assert_eq!(
        write_key_file_atomic(&link, &key)
            .expect_err("symlink write")
            .code(),
        "VAULT_KEY_FILE_UNSAFE"
    );
    assert_eq!(
        remove_key_file(&link).expect_err("symlink remove").code(),
        "VAULT_KEY_FILE_UNSAFE"
    );
    assert!(target.exists());
}

#[test]
fn workspace_secret_helpers_mirror_node_persist_and_hydrate() {
    let key = DataKey::from_slice(&[3_u8; DATA_KEY_LENGTH]).expect("key");
    let codec = SecretCodec::new(key);
    let preserved_sync_cipher = codec.encrypt("preserved-webdav").expect("encrypt");
    let mut workspace = json!({
        "machines": [
            {
                "id": "m1",
                "authValue": "machine-secret-中文-🔐",
                "keyPass": "",
                "keyPassEnc": "stale-key-pass",
                "sudoPassword": "sudo-secret",
                "password": "legacy-plaintext",
                "unknownMachineField": {"keep": true}
            },
            {
                "id": "m2",
                "authValueEnc": "already-encrypted"
            }
        ],
        "providers": [
            {
                "id": "p1",
                "api_key": "provider-secret",
                "api_key_enc": "stale-provider"
            }
        ],
        "settings": {
            "autoRefresh": true,
            "githubSync": {
                "token": "gh-token",
                "webdavPassword": "",
                "webdavPasswordEnc": preserved_sync_cipher,
                "passphrase": "sync-passphrase"
            }
        },
        "futureSection": {"feature": true}
    });

    seal_workspace_secrets(&mut workspace, &codec).expect("seal");
    let serialized = serde_json::to_string(&workspace).expect("serialize");
    for plaintext in [
        "machine-secret-中文-🔐",
        "sudo-secret",
        "legacy-plaintext",
        "provider-secret",
        "gh-token",
        "sync-passphrase",
    ] {
        assert!(!serialized.contains(plaintext), "leaked {plaintext}");
    }
    assert_eq!(
        workspace["machines"][1]["authValueEnc"],
        "already-encrypted"
    );
    assert!(workspace["machines"][0].get("keyPassEnc").is_none());
    assert!(workspace["machines"][0].get("password").is_none());
    assert_eq!(
        workspace["machines"][0]["unknownMachineField"]["keep"],
        true
    );
    assert_eq!(
        workspace["settings"]["githubSync"]["webdavPasswordEnc"],
        preserved_sync_cipher
    );

    workspace["machines"][1]["authValueEnc"] = json!(codec.encrypt("second-secret").unwrap());
    hydrate_workspace_secrets(&mut workspace, &codec).expect("hydrate");
    assert_eq!(
        workspace["machines"][0]["authValue"],
        "machine-secret-中文-🔐"
    );
    assert_eq!(workspace["machines"][0]["sudoPassword"], "sudo-secret");
    assert!(workspace["machines"][0].get("keyPass").is_none());
    assert_eq!(workspace["machines"][1]["authValue"], "second-secret");
    assert_eq!(workspace["providers"][0]["api_key"], "provider-secret");
    assert_eq!(workspace["settings"]["githubSync"]["token"], "gh-token");
    assert_eq!(
        workspace["settings"]["githubSync"]["webdavPassword"],
        "preserved-webdav"
    );
    assert_eq!(
        workspace["settings"]["githubSync"]["passphrase"],
        "sync-passphrase"
    );

    workspace["machines"][0]["authValueEnc"] = json!("not-valid-base64!");
    assert_eq!(
        hydrate_workspace_secrets(&mut workspace, &codec)
            .expect_err("corrupt encrypted field")
            .code(),
        "VAULT_INVALID_FORMAT"
    );
}

#[test]
fn secret_helpers_validate_container_and_field_types() {
    let codec = SecretCodec::new(DataKey::from_bytes([4_u8; DATA_KEY_LENGTH]));
    let mut array = json!([]);
    assert_eq!(
        seal_workspace_secrets(&mut array, &codec)
            .expect_err("not object")
            .code(),
        "VAULT_INVALID_SECRET_FIELD"
    );

    let mut machine = json!({"authValue": 42});
    assert_eq!(
        orbit_storage::vault::seal_machine_secret_fields(&mut machine, &codec)
            .expect_err("not string")
            .code(),
        "VAULT_INVALID_SECRET_FIELD"
    );
    let mut bad_encrypted = json!({"authValueEnc": {"nested": true}});
    assert_eq!(
        orbit_storage::vault::hydrate_machine_secret_fields(&mut bad_encrypted, &codec)
            .expect_err("not string")
            .code(),
        "VAULT_INVALID_SECRET_FIELD"
    );
}

#[test]
fn debug_output_redacts_keys_and_codecs() {
    let key = DataKey::from_bytes([0xab; DATA_KEY_LENGTH]);
    let codec = SecretCodec::new(DataKey::from_bytes([0xcd; DATA_KEY_LENGTH]));
    assert_eq!(format!("{key:?}"), "DataKey([REDACTED])");
    assert_eq!(format!("{codec:?}"), "SecretCodec([REDACTED])");
}
