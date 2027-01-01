use std::fs;
use std::path::Path;

use orbit_domain::{MachineInput, MachineStatus, MachineStatusReport, SecretString};
use orbit_runtime::{HostKeyProbe, NativeRuntime, RuntimePaths, RuntimeStatus};
use orbit_storage::vault::{hash_password_scrypt, write_key_file_atomic};
use orbit_storage::{DataKey, SecretCodec, Storage, VaultEnvelope};
use orbit_transport::{host_key_fingerprint, known_host_pin};
use russh::keys::{Algorithm, PrivateKey};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

fn paths(root: &Path) -> RuntimePaths {
    RuntimePaths::for_data_dir(root)
}

fn fixed_key(byte: u8) -> DataKey {
    DataKey::from_bytes([byte; 32])
}

fn input(name: &str, password: &str) -> MachineInput {
    MachineInput {
        name: Some(name.to_owned()),
        host: Some("192.0.2.10".to_owned()),
        port: Some(22),
        user: Some("ops".to_owned()),
        auth_method: Some("password".to_owned()),
        auth_value: Some(SecretString::from(password)),
        ..MachineInput::default()
    }
}

fn legacy_value(encrypted_password: Option<String>, security: &[(&str, Value)]) -> Value {
    let mut machine = json!({
        "id": "legacy-node",
        "name": "Legacy Node",
        "ip": "10.0.0.8",
        "port": 22,
        "userName": "ops",
        "authType": "password",
        "statusState": "online",
        "lastCheckedAt": 1000,
        "latencyMs": 22
    });
    if let Some(encrypted_password) = encrypted_password {
        machine["authValueEnc"] = Value::String(encrypted_password);
    }
    let mut document = json!({
        "schema": 1,
        "machines": [machine],
        "settings": {
            "autoRefresh": false,
            "autoRefreshConfigured": true
        },
        "futureSection": {
            "keep": true
        }
    });
    for (key, value) in security {
        document[*key] = value.clone();
    }
    document
}

fn write_legacy(root: &Path, document: &Value) -> Vec<u8> {
    fs::create_dir_all(root).expect("data dir");
    let bytes = serde_json::to_vec_pretty(document).expect("legacy json");
    fs::write(root.join("orbit-data.json"), &bytes).expect("write legacy");
    bytes
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[test]
fn fresh_workspace_persists_encrypted_nodes_across_reopen() {
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = paths(temp.path());
    let runtime = NativeRuntime::open(paths.clone()).expect("open runtime");
    assert_eq!(
        runtime.status().expect("status"),
        RuntimeStatus::Open {
            has_password: false
        }
    );
    assert!(paths.key_file.is_file());
    assert!(
        runtime
            .list_nodes_blocking()
            .expect("empty list")
            .is_empty()
    );

    let created = runtime
        .create_node_blocking(input("Production", "super-secret-password"))
        .expect("create node");
    assert_eq!(created.name, "Production");
    assert!(created.has_credential);
    assert!(!format!("{created:?}").contains("super-secret-password"));

    let updated = runtime
        .update_node_blocking(
            created.id.as_str(),
            orbit_domain::MachineInput {
                is_top: Some(true),
                ..MachineInput::default()
            },
        )
        .expect("update node");
    assert_eq!(updated.machine.name, "Production");

    runtime
        .record_status_blocking(
            created.id.as_str(),
            MachineStatusReport {
                status: MachineStatus::Online,
                checked_at: Some(1234),
                latency_ms: Some(18),
                refresh_error: None,
            },
        )
        .expect("status");
    drop(runtime);

    let database = fs::read(&paths.database).expect("database bytes");
    assert!(
        !contains_bytes(&database, b"super-secret-password"),
        "plaintext credential must not be persisted"
    );
    let reopened = NativeRuntime::open(paths).expect("reopen");
    let nodes = reopened.list_nodes_blocking().expect("list");
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].name, "Production");
    assert_eq!(nodes[0].status, MachineStatus::Online);
    assert_eq!(nodes[0].latency_ms, Some(18));
}

#[test]
fn unprotected_legacy_import_uses_key_file_and_preserves_original() {
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = paths(temp.path());
    let key = fixed_key(0x11);
    write_key_file_atomic(&paths.key_file, &key).expect("write key");
    let legacy = legacy_value(
        Some(
            SecretCodec::new(key)
                .encrypt("legacy-secret")
                .expect("encrypt"),
        ),
        &[],
    );
    let original = write_legacy(temp.path(), &legacy);

    let runtime = NativeRuntime::open(paths.clone()).expect("open");
    assert!(runtime.status().expect("status").is_open());
    let nodes = runtime.list_nodes_blocking().expect("list");
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].id.as_str(), "legacy-node");
    assert!(nodes[0].has_credential);
    assert_eq!(nodes[0].status, MachineStatus::Online);
    assert_eq!(
        fs::read(&paths.legacy_json).expect("legacy bytes"),
        original
    );
    assert!(paths.database.is_file());
}

#[test]
fn password_hash_and_key_file_upgrade_to_vault_then_restart_locked() {
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = paths(temp.path());
    let key = fixed_key(0x22);
    write_key_file_atomic(&paths.key_file, &key).expect("write key");
    let password_hash = hash_password_scrypt("correct horse").expect("hash");
    let legacy = legacy_value(
        Some(
            SecretCodec::new(key)
                .encrypt("legacy-secret")
                .expect("encrypt"),
        ),
        &[("passwordHash", Value::String(password_hash))],
    );
    let original = write_legacy(temp.path(), &legacy);

    let runtime = NativeRuntime::open(paths.clone()).expect("open");
    assert_eq!(
        runtime.status().expect("status"),
        RuntimeStatus::Locked {
            has_password: true,
            has_vault: false
        }
    );
    assert!(!paths.database.exists());

    assert_eq!(
        runtime.unlock("wrong password").expect_err("wrong").code(),
        "WORKSPACE_PASSWORD_INCORRECT"
    );
    assert!(runtime.status().expect("status").is_locked());
    assert!(paths.key_file.is_file());
    assert_eq!(
        fs::read(&paths.legacy_json).expect("legacy bytes"),
        original
    );
    assert!(!paths.database.exists());

    assert_eq!(
        runtime.unlock("correct horse").expect("unlock"),
        RuntimeStatus::Open { has_password: true }
    );
    let nodes = runtime.list_nodes_blocking().expect("list");
    assert_eq!(nodes.len(), 1);
    assert!(nodes[0].has_credential);
    assert!(!paths.key_file.exists());

    let storage = Storage::open(&paths.database).expect("storage");
    let security = storage.security_sections().expect("security");
    assert!(
        security
            .password_hash
            .as_deref()
            .is_some_and(|value| value.starts_with("scrypt$"))
    );
    assert!(security.vault.is_some());
    drop(storage);
    drop(runtime);

    let reopened = NativeRuntime::open(paths.clone()).expect("reopen");
    assert_eq!(
        reopened.status().expect("status"),
        RuntimeStatus::Locked {
            has_password: true,
            has_vault: true
        }
    );
    assert_eq!(
        reopened.unlock("wrong").expect_err("wrong").code(),
        "WORKSPACE_PASSWORD_INCORRECT"
    );
    assert_eq!(
        reopened.unlock("correct horse").expect("unlock again"),
        RuntimeStatus::Open { has_password: true }
    );
    assert_eq!(reopened.list_nodes_blocking().expect("list").len(), 1);
}

#[test]
fn legacy_vault_unlocks_and_rehashes_legacy_sha256_password() {
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = paths(temp.path());
    let key = fixed_key(0x33);
    let vault = VaultEnvelope::wrap(&key, "vault-password").expect("vault");
    let legacy_sha = Sha256::digest(b"vault-password")
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let legacy = legacy_value(
        Some(
            SecretCodec::new(key)
                .encrypt("legacy-secret")
                .expect("encrypt"),
        ),
        &[
            ("passwordHash", Value::String(legacy_sha)),
            ("vault", serde_json::to_value(&vault).expect("vault json")),
        ],
    );
    write_legacy(temp.path(), &legacy);

    let runtime = NativeRuntime::open(paths.clone()).expect("open");
    assert_eq!(
        runtime.status().expect("status"),
        RuntimeStatus::Locked {
            has_password: true,
            has_vault: true
        }
    );
    assert_eq!(
        runtime.unlock("wrong").expect_err("wrong").code(),
        "WORKSPACE_PASSWORD_INCORRECT"
    );
    runtime.unlock("vault-password").expect("unlock");
    assert_eq!(runtime.list_nodes_blocking().expect("list").len(), 1);

    let storage = Storage::open(&paths.database).expect("storage");
    let security = storage.security_sections().expect("security");
    assert!(
        security
            .password_hash
            .as_deref()
            .is_some_and(|value| value.starts_with("scrypt$"))
    );
    assert!(security.vault.is_some());
}

#[test]
fn missing_or_wrong_key_fails_closed_without_plaintext_fallback() {
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = paths(temp.path());
    let key = fixed_key(0x44);
    let encrypted = SecretCodec::new(key)
        .encrypt("secret-value")
        .expect("encrypt");

    let missing = legacy_value(Some(encrypted.clone()), &[]);
    write_legacy(temp.path(), &missing);
    let error = NativeRuntime::open(paths.clone()).expect_err("missing key must fail");
    assert_eq!(error.code(), "WORKSPACE_KEY_MISSING");
    assert!(!paths.key_file.exists());
    assert!(!paths.database.exists());

    write_key_file_atomic(&paths.key_file, &fixed_key(0x55)).expect("wrong key");
    let runtime = NativeRuntime::open(paths.clone()).expect("open with wrong key");
    let error = runtime
        .list_nodes_blocking()
        .expect_err("wrong key must reject ciphertext");
    assert!(!error.to_string().is_empty());
    assert_eq!(fs::read(&paths.key_file).expect("key file").len(), 32);
}

#[test]
fn plaintext_legacy_credentials_are_rejected_before_creating_a_workspace() {
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = paths(temp.path());
    let mut legacy = legacy_value(None, &[]);
    legacy["machines"][0]["authValue"] = Value::String("plaintext-password".to_owned());
    write_legacy(temp.path(), &legacy);

    let error = NativeRuntime::open(paths.clone()).expect_err("plaintext secrets must fail");
    assert_eq!(error.code(), "LEGACY_WORKSPACE_INVALID");
    assert!(!error.to_string().contains("plaintext-password"));
    assert!(!paths.database.exists());
    assert!(!paths.key_file.exists());
}

#[test]
fn locked_password_hash_without_key_and_with_ciphertext_fails_closed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = paths(temp.path());
    let key = fixed_key(0x66);
    let legacy = legacy_value(
        Some(
            SecretCodec::new(key)
                .encrypt("secret-value")
                .expect("encrypt"),
        ),
        &[(
            "passwordHash",
            Value::String(hash_password_scrypt("password").expect("hash")),
        )],
    );
    write_legacy(temp.path(), &legacy);

    let runtime = NativeRuntime::open(paths.clone()).expect("open locked");
    let error = runtime.unlock("password").expect_err("missing key");
    assert_eq!(error.code(), "WORKSPACE_KEY_MISSING");
    assert!(!paths.key_file.exists());
    assert!(!paths.database.exists());
    assert!(runtime.status().expect("status").is_locked());
}

#[test]
fn lock_drops_live_service_until_password_is_entered_again() {
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = paths(temp.path());
    let key = fixed_key(0x77);
    let vault = VaultEnvelope::wrap(&key, "password").expect("vault");
    let legacy = legacy_value(
        Some(
            SecretCodec::new(key)
                .encrypt("secret-value")
                .expect("encrypt"),
        ),
        &[
            (
                "passwordHash",
                Value::String(hash_password_scrypt("password").expect("hash")),
            ),
            ("vault", serde_json::to_value(&vault).expect("vault json")),
        ],
    );
    write_legacy(temp.path(), &legacy);

    let runtime = NativeRuntime::open(paths.clone()).expect("open");
    runtime.unlock("password").expect("unlock");
    assert_eq!(runtime.list_nodes_blocking().expect("list").len(), 1);
    assert_eq!(
        runtime.lock().expect("lock"),
        RuntimeStatus::Locked {
            has_password: true,
            has_vault: true
        }
    );
    assert_eq!(
        runtime.list_nodes_blocking().expect_err("locked").code(),
        "WORKSPACE_LOCKED"
    );
    runtime.unlock("password").expect("unlock again");
    assert_eq!(runtime.list_nodes_blocking().expect("list").len(), 1);
}

#[test]
fn host_key_trust_persists_to_machine_and_isolated_known_hosts() {
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = paths(temp.path());
    let runtime = NativeRuntime::open(paths.clone()).expect("open runtime");
    let created = runtime
        .create_node_blocking(input("TOFU Node", "secret-password"))
        .expect("create node");
    let machine_id = created.id.to_string();

    assert_eq!(
        runtime
            .check_node_blocking(&machine_id)
            .expect_err("untrusted host key")
            .code(),
        "SSH_HOST_KEY_UNKNOWN"
    );

    let mut rng = rand::rng();
    let key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("private key");
    let encoded = key.public_key().to_openssh().expect("public key");
    let fields = encoded.split_whitespace().collect::<Vec<_>>();
    let probe = HostKeyProbe {
        host: "192.0.2.10".to_owned(),
        port: 22,
        algorithm: fields[0].to_owned(),
        fingerprint: host_key_fingerprint(key.public_key()),
        public_key: format!("{} {}", fields[0], fields[1]),
    };
    let trusted = runtime
        .trust_host_key_blocking(&machine_id, &probe)
        .expect("trust host key");
    assert_eq!(trusted.host_key.fingerprint, probe.fingerprint);
    assert_eq!(trusted.host_key.algorithm, "ssh-ed25519");
    assert!(trusted.host_key.verified_at > 0);
    assert_eq!(
        known_host_pin(&paths.data_dir.join("known-hosts"), "192.0.2.10", 22).expect("known_hosts"),
        Some(probe.fingerprint.clone())
    );

    let forged = HostKeyProbe {
        fingerprint: "SHA256:forged-fingerprint".to_owned(),
        ..probe.clone()
    };
    assert_eq!(
        runtime
            .trust_host_key_blocking(&machine_id, &forged)
            .expect_err("forged fingerprint")
            .code(),
        "INVALID_ARGUMENT"
    );
    assert_eq!(
        known_host_pin(&paths.data_dir.join("known-hosts"), "192.0.2.10", 22).expect("known_hosts"),
        Some(probe.fingerprint.clone())
    );

    let wrong_host = HostKeyProbe {
        host: "192.0.2.99".to_owned(),
        ..probe
    };
    assert_eq!(
        runtime
            .trust_host_key_blocking(&machine_id, &wrong_host)
            .expect_err("mismatched host")
            .code(),
        "INVALID_ARGUMENT"
    );

    let reset = runtime
        .reset_host_key_blocking(&machine_id)
        .expect("reset host key");
    assert!(reset.host_key.fingerprint.is_empty());
    assert_eq!(reset.host_key.verified_at, 0);
    assert_eq!(
        known_host_pin(&paths.data_dir.join("known-hosts"), "192.0.2.10", 22).expect("known_hosts"),
        None
    );
}

#[test]
fn native_encrypted_backup_exports_and_restores_consistent_workspace() {
    let temp = tempfile::tempdir().expect("tempdir");
    let paths = paths(temp.path());
    let runtime = NativeRuntime::open(paths.clone()).expect("open runtime");
    let before = runtime
        .create_node_blocking(input("Before Backup", "secret-password"))
        .expect("create before node");

    let mut rng = rand::rng();
    let key = PrivateKey::random(&mut rng, Algorithm::Ed25519).expect("private key");
    let encoded = key.public_key().to_openssh().expect("public key");
    let fields = encoded.split_whitespace().collect::<Vec<_>>();
    let probe = HostKeyProbe {
        host: "192.0.2.10".to_owned(),
        port: 22,
        algorithm: fields[0].to_owned(),
        fingerprint: host_key_fingerprint(key.public_key()),
        public_key: format!("{} {}", fields[0], fields[1]),
    };
    runtime
        .trust_host_key_blocking(before.id.as_str(), &probe)
        .expect("trust host key");

    let backup_path = temp.path().join("workspace.orbitbackup");
    let exported = runtime
        .export_native_backup_blocking("correct-horse-battery", &backup_path)
        .expect("export backup");
    assert_eq!(exported.path, backup_path);
    assert!(exported.bytes > 0);
    assert!(backup_path.is_file());

    runtime
        .create_node_blocking(input("After Backup", "other-password"))
        .expect("create after node");
    runtime
        .reset_host_key_blocking(before.id.as_str())
        .expect("clear trust before restore");
    assert_eq!(runtime.list_nodes_blocking().expect("nodes").len(), 2);

    let wrong = runtime
        .restore_native_backup_blocking("wrong-password-123", &backup_path)
        .expect_err("wrong backup password");
    assert_eq!(wrong.code(), "BACKUP_AUTH_FAILED");
    let nodes = runtime
        .list_nodes_blocking()
        .expect("nodes after wrong password");
    assert_eq!(nodes.len(), 2);
    assert_eq!(
        known_host_pin(&paths.data_dir.join("known-hosts"), "192.0.2.10", 22).expect("known_hosts"),
        None
    );

    let restored = runtime
        .restore_native_backup_blocking("correct-horse-battery", &backup_path)
        .expect("restore backup");
    assert!(restored.status.is_open());
    assert!(restored.recovery_path.is_file());
    let nodes = runtime.list_nodes_blocking().expect("nodes after restore");
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].name, "Before Backup");
    assert_eq!(
        known_host_pin(&paths.data_dir.join("known-hosts"), "192.0.2.10", 22)
            .expect("known_hosts after restore"),
        Some(probe.fingerprint)
    );
}
