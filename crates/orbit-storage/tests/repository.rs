use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use orbit_core::{NodeRepository, NodeService, WorkspaceStore};
use orbit_domain::{
    AuthMethod, ErrorCode, Machine, MachineId, MachineInput, MachineProtocol, MachineStatus,
    MachineStatusReport, SecretString, WorkspaceLock, WorkspaceSettings,
};
use orbit_storage::vault::{DataKey, SecretCodec};
use orbit_storage::{ImportOptions, SqliteWorkspace};
use serde_json::json;

fn fixed_codec(byte: u8) -> SecretCodec {
    SecretCodec::new(DataKey::from_slice(&[byte; 32]).expect("fixed data key"))
}

fn id(value: &str) -> MachineId {
    MachineId::parse(value).expect("machine id")
}

fn input(host: &str, password: &str) -> MachineInput {
    MachineInput {
        name: Some(format!("Node {host}")),
        host: Some(host.to_owned()),
        port: Some(22),
        user: Some("ops".to_owned()),
        auth_method: Some("password".to_owned()),
        auth_value: Some(SecretString::from(password)),
        sudo_password: Some(SecretString::from(format!("{password}-sudo"))),
        ..MachineInput::default()
    }
}

fn node_service(workspace: Arc<SqliteWorkspace>) -> NodeService {
    let nodes: Arc<dyn NodeRepository> = workspace.clone();
    let store: Arc<dyn WorkspaceStore> = workspace;
    NodeService::new(nodes, store)
}

fn assert_files_do_not_contain(root: &Path, forbidden: &[&str]) {
    for entry in fs::read_dir(root).expect("read temp directory") {
        let path = entry.expect("directory entry").path();
        if !path.is_file() {
            continue;
        }
        let bytes = fs::read(&path).expect("read database artifact");
        for needle in forbidden {
            assert!(
                !bytes
                    .windows(needle.len())
                    .any(|window| window == needle.as_bytes()),
                "plaintext secret found in {}",
                path.display()
            );
        }
    }
}

#[tokio::test]
async fn node_service_roundtrips_encrypted_machines_across_reopen() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = directory.path().join("orbit.sqlite3");
    let codec = fixed_codec(0x31);

    let (order, status, raw, top) = {
        let workspace = Arc::new(SqliteWorkspace::open(&database, codec.clone()).expect("open"));
        let service = node_service(workspace.clone());

        service
            .create_with_id(
                id("prod"),
                MachineInput {
                    name: Some("Production".to_owned()),
                    host: Some("192.0.2.10".to_owned()),
                    port: Some(2222),
                    user: Some("deploy".to_owned()),
                    auth_method: Some("password".to_owned()),
                    auth_value: Some(SecretString::from("production-secret-中文")),
                    sudo_password: Some(SecretString::from("production-sudo-secret")),
                    proxy_jump: Some("bastion.internal:2200".to_owned()),
                    group_id: Some("prod".to_owned()),
                    remark: Some("primary".to_owned()),
                    position: Some(10),
                    login_shell: Some("/bin/zsh".to_owned()),
                    ..MachineInput::default()
                },
                1_000,
            )
            .await
            .expect("create prod");

        service
            .create_with_id(
                id("top"),
                MachineInput {
                    is_top: Some(true),
                    position: Some(20),
                    outbound_proxy_mode: Some("socks5".to_owned()),
                    outbound_proxy_host: Some("127.0.0.1".to_owned()),
                    outbound_proxy_port: Some(1080),
                    outbound_proxy_username: Some("proxy-user".to_owned()),
                    outbound_proxy_password: Some(SecretString::from("top-proxy-secret")),
                    identity_agent: Some("~/.ssh/agent.sock".to_owned()),
                    forward_agent: Some(true),
                    ..input("192.0.2.20", "top-secret")
                },
                1_100,
            )
            .await
            .expect("create top");

        let updated = service
            .update(
                &id("prod"),
                MachineInput {
                    remark: Some("primary-renamed".to_owned()),
                    ..MachineInput::default()
                },
                1_500,
            )
            .await
            .expect("metadata update");
        assert!(!updated.connection_change.changed);
        assert_eq!(updated.machine.remark, "primary-renamed");

        let online = service
            .record_status(
                &id("prod"),
                MachineStatusReport {
                    status: MachineStatus::Online,
                    checked_at: Some(1_600),
                    latency_ms: Some(27),
                    refresh_error: None,
                },
                1_600,
            )
            .await
            .expect("record status");
        assert_eq!(online.status, MachineStatus::Online);
        assert_eq!(online.latency_ms, Some(27));

        let order = service
            .list()
            .await
            .expect("list")
            .into_iter()
            .map(|machine| machine.id.as_str().to_owned())
            .collect::<Vec<_>>();
        let status = service.get(&id("prod")).await.expect("public get");
        let raw = NodeRepository::get(workspace.as_ref(), &id("prod"))
            .await
            .expect("raw get")
            .expect("raw machine");
        let top = NodeRepository::get(workspace.as_ref(), &id("top"))
            .await
            .expect("raw top")
            .expect("top machine");
        (order, status, raw, top)
    };

    assert_eq!(order, vec!["top", "prod"]);
    assert_eq!(status.status, MachineStatus::Online);
    assert!(status.has_credential);
    assert!(status.has_sudo_password);
    assert!(!format!("{status:?}").contains("production-secret"));
    assert_eq!(
        raw.credentials.auth_value.expose(),
        "production-secret-中文"
    );
    assert_eq!(
        raw.credentials.sudo_password.expose(),
        "production-sudo-secret"
    );
    assert_eq!(raw.proxy_jump.as_str(), "bastion.internal:2200");
    assert_eq!(raw.group_id, "prod");
    assert_eq!(raw.remark, "primary-renamed");
    assert_eq!(raw.login_shell, "/bin/zsh");
    assert_eq!(top.outbound_proxy_mode.as_str(), "socks5");
    assert_eq!(top.outbound_proxy_host, "127.0.0.1");
    assert_eq!(top.outbound_proxy_username, "proxy-user");
    assert_eq!(top.credentials.proxy_password.expose(), "top-proxy-secret");
    assert_eq!(top.identity_agent, "~/.ssh/agent.sock");
    assert!(top.forward_agent);

    assert_files_do_not_contain(
        directory.path(),
        &[
            "production-secret-中文",
            "production-sudo-secret",
            "top-secret",
            "top-secret-sudo",
            "top-proxy-secret",
        ],
    );

    let reopened =
        Arc::new(SqliteWorkspace::open(&database, codec).expect("reopen persisted database"));
    let reopened_service = node_service(reopened.clone());
    let listed = reopened_service.list().await.expect("list after reopen");
    assert_eq!(
        listed
            .iter()
            .map(|machine| machine.id.as_str())
            .collect::<Vec<_>>(),
        vec!["top", "prod"]
    );
    let persisted = reopened_service.get(&id("prod")).await.expect("get");
    assert_eq!(persisted.remark, "primary-renamed");
    assert_eq!(persisted.status, MachineStatus::Online);
    assert_eq!(persisted.latency_ms, Some(27));
    let raw = NodeRepository::get(reopened.as_ref(), &id("prod"))
        .await
        .expect("raw after reopen")
        .expect("persisted machine");
    assert_eq!(
        raw.credentials.auth_value.expose(),
        "production-secret-中文"
    );
    let raw_top = NodeRepository::get(reopened.as_ref(), &id("top"))
        .await
        .expect("raw top after reopen")
        .expect("persisted top");
    assert_eq!(
        raw_top.credentials.proxy_password.expose(),
        "top-proxy-secret"
    );
    assert_eq!(raw_top.outbound_proxy_port, 1080);
    assert!(raw_top.forward_agent);

    let stored = reopened_service
        .create_with_id(id("prod"), input("192.0.2.99", "duplicate"), 2_000)
        .await
        .expect_err("duplicate must conflict");
    assert_eq!(stored.code, ErrorCode::Conflict);
}

#[tokio::test]
async fn ssh_user_certificate_is_encrypted_and_roundtrips_storage() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = directory.path().join("certificate.sqlite3");
    let codec = fixed_codec(0x44);
    let certificate = "ssh-ed25519-cert-v01@openssh.com AAAAcertificateFixture";
    {
        let workspace = Arc::new(SqliteWorkspace::open(&database, codec.clone()).expect("open"));
        let service = node_service(workspace);
        service
            .create_with_id(
                id("cert-node"),
                MachineInput {
                    host: Some("cert.example.com".to_owned()),
                    user: Some("ops".to_owned()),
                    auth_method: Some("key".to_owned()),
                    key_path: Some("/tmp/id_ed25519".to_owned()),
                    key_certificate: Some(SecretString::from(certificate)),
                    ..MachineInput::default()
                },
                1,
            )
            .await
            .expect("create certificate node");
    }
    assert_files_do_not_contain(directory.path(), &["AAAcertificateFixture"]);
    let workspace = Arc::new(SqliteWorkspace::open(&database, codec).expect("reopen"));
    let machine = NodeRepository::get(workspace.as_ref(), &id("cert-node"))
        .await
        .expect("get")
        .expect("machine");
    assert_eq!(machine.credentials.key_certificate.expose(), certificate);
    let public = machine.public_view();
    assert!(public.has_key_certificate);
    assert_eq!(public.key_certificate, certificate);
}

#[tokio::test]
async fn legacy_camelcase_documents_are_hydrated_through_sqlite_adapter() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = directory.path().join("legacy.sqlite3");
    let codec = fixed_codec(0x52);
    let legacy = json!({
        "schema": 1,
        "machines": [
            {
                "id": "legacy-password",
                "name": "  Legacy Password  ",
                "ip": "10.0.0.8",
                "port": "2222",
                "userName": "ops",
                "authType": "pass",
                "authValueEnc": codec.encrypt("legacy-password-secret").unwrap(),
                "sudoPasswordEnc": codec.encrypt("legacy-sudo-secret").unwrap(),
                "proxyJump": "bastion.internal:2200",
                "hostKeyFingerprint": " SHA256:fixture ",
                "hostKeyAlgorithm": "SSH-ED25519",
                "hostKeyVerifiedAt": 500,
                "statusState": "offline",
                "lastCheckedAt": 1200,
                "latencyMs": 31.4,
                "refreshError": "connection refused",
                "groupId": "prod",
                "desc": "legacy description",
                "isTop": 1,
                "position": 4,
                "createdAt": 100,
                "updatedAt": 200,
                "loginShell": " /bin/zsh "
            },
            {
                "id": "legacy-key",
                "name": "Legacy Key",
                "host": "edge.internal",
                "port": 22,
                "user": "deploy",
                "authType": "publickey",
                "keyPath": " ~/.ssh/id_ed25519 ",
                "authValueEnc": codec.encrypt("inline-private-key").unwrap(),
                "keyPassEnc": codec.encrypt("key-passphrase").unwrap(),
                "status": 0,
                "online": true,
                "lastCheckedAt": 900,
                "latencyMs": "17",
                "remark": "edge remark"
            }
        ],
        "settings": {
            "autoRefresh": false,
            "autoRefreshConfigured": true,
            "theme": "dusk",
            "nested": { "flag": true }
        }
    });

    {
        let workspace =
            Arc::new(SqliteWorkspace::open(&database, codec.clone()).expect("open legacy db"));
        let report = workspace
            .import_legacy_json(&legacy.to_string(), ImportOptions::default())
            .expect("import legacy");
        assert_eq!(report.machine_count, 2);
        assert_eq!(report.setting_count, 4);

        let service = node_service(workspace.clone());
        let list = service.list().await.expect("list legacy");
        assert_eq!(
            list.iter()
                .map(|machine| machine.id.as_str())
                .collect::<Vec<_>>(),
            vec!["legacy-password", "legacy-key"]
        );

        let password = NodeRepository::get(workspace.as_ref(), &id("legacy-password"))
            .await
            .expect("get password node")
            .expect("password machine");
        assert_eq!(password.name, "Legacy Password");
        assert_eq!(password.host, "10.0.0.8");
        assert_eq!(password.port, 2222);
        assert_eq!(password.user, "ops");
        assert_eq!(password.protocol, MachineProtocol::Ssh);
        assert_eq!(password.auth_method, AuthMethod::Password);
        assert_eq!(
            password.credentials.auth_value.expose(),
            "legacy-password-secret"
        );
        assert_eq!(
            password.credentials.sudo_password.expose(),
            "legacy-sudo-secret"
        );
        assert_eq!(password.proxy_jump.as_str(), "bastion.internal:2200");
        assert_eq!(password.host_key.fingerprint, "SHA256:fixture");
        assert_eq!(password.host_key.algorithm, "ssh-ed25519");
        assert_eq!(password.host_key.verified_at, 500);
        assert_eq!(password.status, MachineStatus::Offline);
        assert_eq!(password.last_checked_at, Some(1200));
        assert_eq!(password.latency_ms, Some(31));
        assert_eq!(password.refresh_error, "connection refused");
        assert_eq!(password.group_id, "prod");
        assert_eq!(password.remark, "legacy description");
        assert!(password.is_top);
        assert_eq!(password.position, 4);
        assert_eq!(password.created_at, 100);
        assert_eq!(password.updated_at, 200);
        assert_eq!(password.login_shell, "/bin/zsh");

        let key_node = service.get(&id("legacy-key")).await.expect("get key node");
        assert_eq!(key_node.protocol, MachineProtocol::Ssh);
        assert_eq!(key_node.auth_method, AuthMethod::Key);
        assert_eq!(key_node.status, MachineStatus::Online);
        assert!(key_node.online);
        assert_eq!(key_node.latency_ms, Some(17));
        assert_eq!(key_node.remark, "edge remark");
        let key_raw = NodeRepository::get(workspace.as_ref(), &id("legacy-key"))
            .await
            .expect("raw key node")
            .expect("key machine");
        assert_eq!(key_raw.credentials.key_path, "~/.ssh/id_ed25519");
        assert_eq!(
            key_raw.credentials.auth_value.expose(),
            "inline-private-key"
        );
        assert_eq!(key_raw.credentials.key_pass.expose(), "key-passphrase");

        let settings = service.settings().await.expect("legacy settings");
        assert!(!settings.auto_refresh);
        assert!(settings.auto_refresh_configured);
        assert_eq!(settings.extra["theme"], "dusk");
        assert_eq!(settings.extra["nested"]["flag"], true);
    }

    assert_files_do_not_contain(
        directory.path(),
        &[
            "legacy-password-secret",
            "legacy-sudo-secret",
            "inline-private-key",
            "key-passphrase",
        ],
    );

    let reopened = Arc::new(SqliteWorkspace::open(&database, codec).expect("reopen legacy db"));
    let service = node_service(reopened.clone());
    assert_eq!(service.list().await.expect("reopened list").len(), 2);
    let persisted = NodeRepository::get(reopened.as_ref(), &id("legacy-password"))
        .await
        .expect("reopened raw")
        .expect("password node");
    assert_eq!(
        persisted.credentials.auth_value.expose(),
        "legacy-password-secret"
    );
    assert_eq!(
        persisted.credentials.sudo_password.expose(),
        "legacy-sudo-secret"
    );
}

#[tokio::test]
async fn corrupt_ciphertext_wrong_key_and_plaintext_fallback_are_rejected() {
    let fixture = include_str!("fixtures/legacy-workspace.json");
    let workspace =
        Arc::new(SqliteWorkspace::open_in_memory(fixed_codec(0x11)).expect("in-memory workspace"));
    workspace
        .import_legacy_json(fixture, ImportOptions::default())
        .expect("import fixture");
    let error = NodeRepository::list(workspace.as_ref())
        .await
        .expect_err("fixture ciphertext is deliberately invalid");
    assert_eq!(error.code, ErrorCode::Internal);
    assert!(!error.retryable);
    assert!(error.message.contains("VAULT_INVALID_CIPHERTEXT"));

    let encryption_codec = fixed_codec(0x22);
    let wrong_codec = fixed_codec(0x23);
    let encrypted = encryption_codec
        .encrypt("encrypted-secret")
        .expect("encrypt legacy secret");
    let legacy = json!({
        "schema": 1,
        "machines": [{
            "id": "wrong-key",
            "name": "Wrong Key",
            "ip": "192.0.2.40",
            "port": 22,
            "userName": "ops",
            "authType": "password",
            "authValueEnc": encrypted,
            "authValue": "plaintext-must-not-fallback"
        }]
    });

    let wrong_workspace =
        Arc::new(SqliteWorkspace::open_in_memory(wrong_codec).expect("wrong-key workspace"));
    wrong_workspace
        .import_legacy_json(&legacy.to_string(), ImportOptions::default())
        .expect("import encrypted legacy");
    let error = NodeRepository::get(wrong_workspace.as_ref(), &id("wrong-key"))
        .await
        .expect_err("wrong key must fail");
    assert_eq!(error.code, ErrorCode::Internal);
    assert!(!error.retryable);
    assert!(error.message.contains("VAULT_AUTH_FAILED"));
    assert!(!error.message.contains("plaintext-must-not-fallback"));

    let corrupt = json!({
        "schema": 1,
        "machines": [{
            "id": "corrupt",
            "name": "Corrupt",
            "ip": "192.0.2.41",
            "port": 22,
            "userName": "ops",
            "authType": "password",
            "authValueEnc": "bm9kZS1lbmNyeXB0ZWQtcGFzc3dvcmQ=",
            "authValue": "fallback-secret"
        }]
    });
    let corrupt_workspace =
        Arc::new(SqliteWorkspace::open_in_memory(fixed_codec(0x24)).expect("corrupt workspace"));
    corrupt_workspace
        .import_legacy_json(&corrupt.to_string(), ImportOptions::default())
        .expect("import corrupt legacy");
    let error = NodeRepository::get(corrupt_workspace.as_ref(), &id("corrupt"))
        .await
        .expect_err("corrupt ciphertext must fail");
    assert!(error.message.contains("VAULT_INVALID_CIPHERTEXT"));
    assert!(!error.message.contains("fallback-secret"));
}

#[tokio::test]
async fn workspace_lock_and_settings_roundtrip() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = directory.path().join("workspace.sqlite3");
    let codec = fixed_codec(0x61);

    {
        let workspace = Arc::new(SqliteWorkspace::open(&database, codec.clone()).expect("open"));
        let service = node_service(workspace.clone());
        service
            .create_with_id(id("node"), input("192.0.2.50", "secret"), 1)
            .await
            .expect("create while open");

        let mut settings = WorkspaceSettings {
            auto_refresh: false,
            auto_refresh_configured: true,
            extra: BTreeMap::new(),
        };
        settings.extra.insert("theme".to_owned(), json!("ocean"));
        settings
            .extra
            .insert("window".to_owned(), json!({"x": 10, "y": 20}));
        service
            .save_settings(settings.clone())
            .await
            .expect("save settings");
        assert_eq!(service.settings().await.expect("settings"), settings);

        workspace.lock_session().expect("lock");
        assert_eq!(
            service.lock_state().await.expect("lock state"),
            WorkspaceLock::Locked
        );
        let errors = [
            service.list().await.expect_err("list"),
            service.get(&id("node")).await.expect_err("get"),
            service
                .create_with_id(id("other"), input("192.0.2.51", "secret"), 2)
                .await
                .expect_err("create"),
            service.settings().await.expect_err("settings"),
            service
                .save_settings(WorkspaceSettings::default())
                .await
                .expect_err("save settings"),
        ];
        assert!(
            errors
                .iter()
                .all(|error| error.code == ErrorCode::WorkspaceLocked)
        );

        workspace.unlock_session().expect("unlock");
        assert_eq!(
            service.lock_state().await.expect("unlocked state"),
            WorkspaceLock::Open
        );
        assert_eq!(service.list().await.expect("list after unlock").len(), 1);

        let mut conflicting = settings;
        conflicting
            .extra
            .insert("autoRefresh".to_owned(), json!(true));
        assert_eq!(
            service
                .save_settings(conflicting)
                .await
                .expect_err("reserved key")
                .code,
            ErrorCode::InvalidArgument
        );
    }

    let reopened = Arc::new(SqliteWorkspace::open(&database, codec).expect("reopen"));
    let service = node_service(reopened);
    let loaded = service.settings().await.expect("reload settings");
    assert!(!loaded.auto_refresh);
    assert_eq!(loaded.extra["theme"], "ocean");
    assert_eq!(loaded.extra["window"]["y"], 20);

    let protected =
        SqliteWorkspace::open_in_memory(fixed_codec(0x62)).expect("protected in-memory workspace");
    protected
        .import_legacy_json(
            &json!({
                "schema": 1,
                "passwordHash": "scrypt$00$11"
            })
            .to_string(),
            ImportOptions::default(),
        )
        .expect("import protected workspace");
    assert_eq!(
        protected.lock_state().await.expect("schema lock"),
        WorkspaceLock::Locked
    );
    let protected_service = node_service(Arc::new(protected.clone()));
    assert_eq!(
        protected_service
            .list()
            .await
            .expect_err("protected list")
            .code,
        ErrorCode::WorkspaceLocked
    );
    protected
        .unlock_session()
        .expect("unlock protected session");
    assert!(
        protected_service
            .list()
            .await
            .expect("unlocked list")
            .is_empty()
    );
    protected.lock_session().expect("relock protected session");
    assert_eq!(
        protected_service
            .list()
            .await
            .expect_err("relocked list")
            .code,
        ErrorCode::WorkspaceLocked
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repository_missing_operations_and_concurrent_inserts_are_safe() {
    let workspace =
        Arc::new(SqliteWorkspace::open_in_memory(fixed_codec(0x71)).expect("in-memory workspace"));
    assert!(
        NodeRepository::get(workspace.as_ref(), &id("missing"))
            .await
            .expect("get missing")
            .is_none()
    );
    assert!(
        !NodeRepository::delete(workspace.as_ref(), &id("missing"))
            .await
            .expect("delete missing")
    );
    let missing =
        Machine::create(id("missing"), input("192.0.2.60", "secret"), 1).expect("machine");
    assert!(
        !NodeRepository::update(workspace.as_ref(), missing)
            .await
            .expect("update missing")
    );

    let mut tasks = Vec::new();
    for index in 0..12 {
        let workspace = workspace.clone();
        tasks.push(tokio::spawn(async move {
            let machine = Machine::create(
                id(&format!("node-{index}")),
                MachineInput {
                    position: Some(index),
                    ..input(
                        &format!("192.0.2.{}", 100 + index),
                        &format!("secret-{index}"),
                    )
                },
                1_000 + index,
            )
            .expect("machine");
            NodeRepository::insert(workspace.as_ref(), machine).await
        }));
    }
    for task in tasks {
        task.await.expect("join").expect("concurrent insert");
    }
    let machines = NodeRepository::list(workspace.as_ref())
        .await
        .expect("list concurrent");
    assert_eq!(machines.len(), 12);
    for (index, machine) in machines.iter().enumerate() {
        assert_eq!(
            machine.credentials.auth_value.expose(),
            format!("secret-{index}")
        );
    }
}

#[tokio::test]
async fn machine_protocols_roundtrip_and_legacy_protocol_defaults_apply() {
    let directory = tempfile::tempdir().expect("tempdir");
    let database = directory.path().join("protocols.sqlite3");
    let codec = fixed_codec(0x7a);

    let encrypted_password = codec.encrypt("legacy-ftp-secret").expect("encrypt");
    let legacy = json!({
        "schema": 1,
        "machines": [{
            "id": "legacy-ftp",
            "name": "Legacy FTP",
            "host": "ftp.legacy.example",
            "userName": "alice",
            "protocol": "ftp",
            "authType": "password",
            "authValueEnc": encrypted_password
        }]
    });

    {
        let workspace =
            Arc::new(SqliteWorkspace::open(&database, codec.clone()).expect("open workspace"));
        workspace
            .import_legacy_json(&legacy.to_string(), ImportOptions::default())
            .expect("import legacy protocol");

        let imported = NodeRepository::get(workspace.as_ref(), &id("legacy-ftp"))
            .await
            .expect("get legacy ftp")
            .expect("legacy ftp node");
        assert_eq!(imported.protocol, MachineProtocol::Ftp);
        assert_eq!(imported.port, 21);
        assert_eq!(
            imported.credentials.auth_value.expose(),
            "legacy-ftp-secret"
        );

        let service = node_service(workspace.clone());
        let ftps = service
            .create_with_id(
                id("secure-ftp"),
                MachineInput {
                    name: Some("Secure FTP".to_owned()),
                    host: Some("secure.example".to_owned()),
                    port: Some(2121),
                    protocol: Some("ftps".to_owned()),
                    user: Some("deploy".to_owned()),
                    auth_value: Some("ftps-secret".into()),
                    ..MachineInput::default()
                },
                10,
            )
            .await
            .expect("create ftps");
        assert_eq!(ftps.protocol, MachineProtocol::Ftps);

        let mut telnet = Machine::create(id("console"), input("console.example", "ignored"), 20)
            .expect("base machine");
        telnet
            .apply_input(
                MachineInput {
                    protocol: Some("telnet".to_owned()),
                    auth_value: Some(SecretString::default()),
                    ..MachineInput::default()
                },
                21,
            )
            .expect("switch to telnet");
        assert_eq!(telnet.protocol, MachineProtocol::Telnet);
        assert_eq!(telnet.auth_method, AuthMethod::Password);
        NodeRepository::insert(workspace.as_ref(), telnet)
            .await
            .expect("insert telnet");
    }

    let reopened =
        Arc::new(SqliteWorkspace::open(&database, codec).expect("reopen protocol database"));
    let list = NodeRepository::list(reopened.as_ref())
        .await
        .expect("list protocols");
    let protocols = list
        .iter()
        .map(|machine| (machine.id.as_str(), machine.protocol))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(protocols.len(), 3);
    assert_eq!(protocols["legacy-ftp"], MachineProtocol::Ftp);
    assert_eq!(protocols["secure-ftp"], MachineProtocol::Ftps);
    assert_eq!(protocols["console"], MachineProtocol::Telnet);
}
