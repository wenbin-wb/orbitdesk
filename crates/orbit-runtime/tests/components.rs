use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signer as _, SigningKey};
use flate2::Crc;
use flate2::write::DeflateEncoder;
use orbit_components::{Manifest, ManifestFile, manifest_signing_message};
use orbit_runtime::{
    COMPONENT_AUDIT_FILE_NAME, COMPONENT_AUDIT_MAX_ENTRIES, COMPONENT_AUDIT_SCHEMA_VERSION,
    COMPONENT_RUNTIME_LOCK_FILE_NAME, COMPONENT_TRUST_FILE_NAME, COMPONENT_TRUST_SCHEMA_VERSION,
    ComponentAuditEvent, ComponentAuditOperation, ComponentAuditOutcome, ComponentInstallOptions,
    ComponentManifestInfo, ComponentPackageSource, ComponentTrustPolicy, ComponentUpdateStatus,
    ComponentValidationReport, NativeRuntime, RuntimeError, RuntimePaths,
};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tempfile::tempdir;

const ISSUED_AT: u64 = 1_000;
const EXPIRES_AT: u64 = 2_000;
const NOW: u64 = 1_500;
const APP_VERSION: &str = "0.1.0";
const PAYLOAD_PATH: &str = "bin/app.txt";

fn open_runtime(data_dir: impl Into<PathBuf>) -> NativeRuntime {
    NativeRuntime::open(RuntimePaths::for_data_dir(data_dir)).expect("open runtime")
}

fn required_at(now: u64) -> ComponentTrustPolicy {
    ComponentTrustPolicy::required().at(now)
}

fn install_at(now: u64) -> ComponentInstallOptions {
    ComponentInstallOptions::default().at(now)
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[usize::from(byte >> 4)] as char);
        output.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    output
}

fn sha256_hex(bytes: &[u8]) -> String {
    encode_hex(&Sha256::digest(bytes))
}

struct TestSigner {
    key_id: String,
    signing_key: SigningKey,
}

impl TestSigner {
    fn new(seed: u8, key_id: &str) -> Self {
        Self {
            key_id: key_id.to_owned(),
            signing_key: SigningKey::from_bytes(&[seed; 32]),
        }
    }

    fn public_key(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    fn public_key_hex(&self) -> String {
        encode_hex(&self.public_key())
    }

    fn sign(&self, manifest_raw: &[u8]) -> [u8; 64] {
        self.signing_key
            .sign(&manifest_signing_message(manifest_raw))
            .to_bytes()
    }
}

fn manifest_with_name(
    id: &str,
    name: &str,
    version: &str,
    payload_path: &str,
    payload: &[u8],
) -> Manifest {
    Manifest {
        schema_version: 1,
        id: id.to_owned(),
        name: name.to_owned(),
        version: orbit_components::Version::parse(version).expect("version"),
        min_app_version: orbit_components::Version::parse(APP_VERSION).expect("app version"),
        entry: payload_path.to_owned(),
        description: "Offline component test fixture".to_owned(),
        files: vec![ManifestFile {
            path: payload_path.to_owned(),
            size: payload.len() as u64,
            sha256: sha256_hex(payload),
        }],
    }
}

fn manifest(id: &str, name: &str, version: &str, payload: &[u8]) -> Manifest {
    manifest_with_name(id, name, version, PAYLOAD_PATH, payload)
}

fn signature_json(
    signer: &TestSigner,
    manifest_raw: &[u8],
    issued_at: u64,
    expires_at: u64,
    revocation_reason: Option<&str>,
) -> Vec<u8> {
    let signature = signer.sign(manifest_raw);
    let mut value = json!({
        "schema_version": 1,
        "algorithm": "ed25519",
        "key_id": signer.key_id,
        "signature": encode_hex(&signature),
        "signature_encoding": "hex",
        "issued_at": issued_at,
        "expires_at": expires_at,
    });
    if let Some(reason) = revocation_reason {
        value["revocation_reason"] = json!(reason);
    }
    serde_json::to_vec(&value).expect("signature JSON")
}

#[derive(Clone)]
struct ZipEntrySpec {
    name: Vec<u8>,
    data: Vec<u8>,
    method: u16,
    flags: u16,
    external_attrs: u32,
}

impl ZipEntrySpec {
    fn new(name: &str, data: &[u8], method: u16) -> Self {
        Self {
            name: name.as_bytes().to_vec(),
            data: data.to_vec(),
            method,
            flags: 0x0800,
            external_attrs: 0,
        }
    }

    fn stored(name: &str, data: &[u8]) -> Self {
        Self::new(name, data, 0)
    }

    fn unix_mode(mut self, mode: u32) -> Self {
        self.external_attrs = mode << 16;
        self
    }

    fn compressed_data(&self) -> Vec<u8> {
        if self.method == 8 {
            let mut encoder = DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(&self.data).expect("deflate input");
            encoder.finish().expect("deflate finish")
        } else {
            self.data.clone()
        }
    }
}

fn build_zip(entries: &[ZipEntrySpec]) -> Vec<u8> {
    let mut archive = Vec::new();
    let mut central = Vec::new();
    for entry in entries {
        let local_offset = u32::try_from(archive.len()).expect("local offset");
        let compressed = entry.compressed_data();
        let mut crc = Crc::new();
        crc.update(&entry.data);
        let crc = crc.sum();
        let compressed_size = u32::try_from(compressed.len()).expect("compressed size");
        let uncompressed_size = u32::try_from(entry.data.len()).expect("uncompressed size");
        let name_len = u16::try_from(entry.name.len()).expect("name length");

        archive.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
        archive.extend_from_slice(&20_u16.to_le_bytes());
        archive.extend_from_slice(&entry.flags.to_le_bytes());
        archive.extend_from_slice(&entry.method.to_le_bytes());
        archive.extend_from_slice(&0_u16.to_le_bytes());
        archive.extend_from_slice(&0_u16.to_le_bytes());
        archive.extend_from_slice(&crc.to_le_bytes());
        archive.extend_from_slice(&compressed_size.to_le_bytes());
        archive.extend_from_slice(&uncompressed_size.to_le_bytes());
        archive.extend_from_slice(&name_len.to_le_bytes());
        archive.extend_from_slice(&0_u16.to_le_bytes());
        archive.extend_from_slice(&entry.name);
        archive.extend_from_slice(&compressed);

        central.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
        central.extend_from_slice(&0x0314_u16.to_le_bytes());
        central.extend_from_slice(&20_u16.to_le_bytes());
        central.extend_from_slice(&entry.flags.to_le_bytes());
        central.extend_from_slice(&entry.method.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&compressed_size.to_le_bytes());
        central.extend_from_slice(&uncompressed_size.to_le_bytes());
        central.extend_from_slice(&name_len.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&0_u16.to_le_bytes());
        central.extend_from_slice(&entry.external_attrs.to_le_bytes());
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(&entry.name);
    }
    let central_offset = u32::try_from(archive.len()).expect("central offset");
    let central_size = u32::try_from(central.len()).expect("central size");
    let entry_count = u16::try_from(entries.len()).expect("entry count");
    archive.extend_from_slice(&central);
    archive.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
    archive.extend_from_slice(&0_u16.to_le_bytes());
    archive.extend_from_slice(&0_u16.to_le_bytes());
    archive.extend_from_slice(&entry_count.to_le_bytes());
    archive.extend_from_slice(&entry_count.to_le_bytes());
    archive.extend_from_slice(&central_size.to_le_bytes());
    archive.extend_from_slice(&central_offset.to_le_bytes());
    archive.extend_from_slice(&0_u16.to_le_bytes());
    archive
}

fn signed_package_options(
    manifest: &Manifest,
    payload: &[(&str, &[u8])],
    signer: &TestSigner,
    payload_method: u16,
    extra_entries: &[ZipEntrySpec],
    revocation_reason: Option<&str>,
) -> Vec<u8> {
    let manifest_raw = manifest.to_json().expect("manifest JSON");
    let signature_raw = signature_json(
        signer,
        &manifest_raw,
        ISSUED_AT,
        EXPIRES_AT,
        revocation_reason,
    );
    let mut entries = vec![
        ZipEntrySpec::stored("manifest.json", &manifest_raw),
        ZipEntrySpec::stored("signature.json", &signature_raw),
    ];
    for (path, bytes) in payload {
        entries.push(ZipEntrySpec::new(path, bytes, payload_method));
    }
    entries.extend_from_slice(extra_entries);
    build_zip(&entries)
}

fn signed_package(
    manifest: &Manifest,
    payload: &[(&str, &[u8])],
    signer: &TestSigner,
    issued_at: u64,
    expires_at: u64,
) -> Vec<u8> {
    let manifest_raw = manifest.to_json().expect("manifest JSON");
    let signature_raw = signature_json(signer, &manifest_raw, issued_at, expires_at, None);
    let mut entries = vec![
        ZipEntrySpec::stored("manifest.json", &manifest_raw),
        ZipEntrySpec::stored("signature.json", &signature_raw),
    ];
    for (path, bytes) in payload {
        entries.push(ZipEntrySpec::stored(path, bytes));
    }
    build_zip(&entries)
}

fn unsigned_package(manifest: &Manifest, payload: &[(&str, &[u8])]) -> Vec<u8> {
    let manifest_raw = manifest.to_json().expect("manifest JSON");
    let mut entries = vec![ZipEntrySpec::stored("manifest.json", &manifest_raw)];
    for (path, bytes) in payload {
        entries.push(ZipEntrySpec::stored(path, bytes));
    }
    build_zip(&entries)
}

fn package_for(
    signer: &TestSigner,
    id: &str,
    name: &str,
    version: &str,
    payload: &[u8],
) -> Vec<u8> {
    let manifest = manifest(id, name, version, payload);
    signed_package(
        &manifest,
        &[(PAYLOAD_PATH, payload)],
        signer,
        ISSUED_AT,
        EXPIRES_AT,
    )
}

fn trust_bundle(signer: &TestSigner) -> String {
    serde_json::to_string_pretty(&json!({
        "schema_version": COMPONENT_TRUST_SCHEMA_VERSION,
        "keys": [{
            "key_id": signer.key_id,
            "public_key": signer.public_key_hex(),
            "public_key_encoding": "hex",
            "note": "test release key",
        }],
        "revocations": [],
    }))
    .expect("trust JSON")
}

fn write_package(directory: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = directory.join(name);
    fs::write(&path, bytes).expect("write package");
    path
}

fn expect_error<T>(result: Result<T, RuntimeError>, needle: &str) -> RuntimeError {
    match result {
        Ok(_) => panic!("expected error containing {needle}"),
        Err(error) => {
            assert!(
                error.to_string().contains(needle),
                "expected {needle:?} in {error}"
            );
            error
        }
    }
}

fn expect_invalid(
    report: ComponentValidationReport,
    error_code: &str,
) -> ComponentValidationReport {
    assert!(
        !report.valid,
        "validation unexpectedly succeeded: {report:?}"
    );
    assert_eq!(report.error_code.as_deref(), Some(error_code), "{report:?}");
    assert!(report.error_message.is_some());
    report
}

fn component_dir(data_dir: &Path, component_id: &str) -> PathBuf {
    data_dir
        .join("components")
        .join("components")
        .join(component_id)
}

#[cfg(unix)]
fn assert_private_tree(root: &Path) {
    use std::os::unix::fs::PermissionsExt as _;

    let metadata = fs::symlink_metadata(root).expect("tree metadata");
    assert!(!metadata.file_type().is_symlink());
    let expected_mode = if metadata.is_dir() { 0o700 } else { 0o600 };
    assert_eq!(
        metadata.permissions().mode() & 0o777,
        expected_mode,
        "unexpected permissions for {}",
        root.display()
    );
    if metadata.is_dir() {
        for entry in fs::read_dir(root).expect("tree directory") {
            assert_private_tree(&entry.expect("tree entry").path());
        }
    }
}

#[test]
fn components_trust_import_install_status_rollback_remove_recover_end_to_end() {
    let temporary = tempdir().expect("tempdir");
    let data_dir = temporary.path().join("data");
    let runtime = open_runtime(&data_dir);
    let signer = TestSigner::new(11, "release-key");
    let main_v1 = package_for(
        &signer,
        "com.example.main",
        "Beta Tool",
        "1.0.0",
        b"main version one",
    );
    let main_v2 = package_for(
        &signer,
        "com.example.main",
        "Beta Tool",
        "2.0.0",
        b"main version two",
    );
    let zeta_v1 = package_for(
        &signer,
        "com.example.zeta",
        "Alpha Tool",
        "1.0.0",
        b"zeta version one",
    );
    let main_v1_path = write_package(temporary.path(), "main-v1.zip", &main_v1);
    let main_v2_path = write_package(temporary.path(), "main-v2.zip", &main_v2);
    let zeta_v1_path = write_package(temporary.path(), "zeta-v1.zip", &zeta_v1);

    let untrusted_error = expect_error(
        runtime.component_install_blocking(&main_v1_path, install_at(NOW)),
        "SIGNATURE_UNKNOWN_KEY",
    );
    assert_eq!(
        untrusted_error.component_code(),
        Some("SIGNATURE_UNKNOWN_KEY")
    );
    let before_trust = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Path(&main_v1_path),
            required_at(NOW),
        )
        .expect("validation report");
    expect_invalid(before_trust, "SIGNATURE_UNKNOWN_KEY");

    let registry = runtime
        .component_trust_import_blocking(&trust_bundle(&signer))
        .expect("import trust");
    assert_eq!(registry.keys.len(), 1);
    assert_eq!(registry.keys[0].key_id, "release-key");
    assert_eq!(registry.keys[0].public_key, signer.public_key_hex());

    let valid = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Path(&main_v1_path),
            required_at(NOW),
        )
        .expect("validated report");
    assert!(valid.valid);
    assert!(valid.signature_verified);
    assert!(valid.signature_required);
    assert_eq!(valid.file_count, 1);
    assert_eq!(
        valid
            .signature
            .as_ref()
            .map(|signature| signature.key_id.as_str()),
        Some("release-key")
    );

    let first = runtime
        .component_install_blocking(&main_v1_path, install_at(NOW))
        .expect("install v1");
    assert_eq!(
        first
            .status
            .current
            .as_ref()
            .map(|release| release.manifest.version.as_str()),
        Some("1.0.0")
    );
    assert!(first.status.previous.is_none());
    assert!(!first.status.rollback_available);
    assert_eq!(
        first
            .status
            .current
            .as_ref()
            .expect("current release")
            .manifest_digest
            .len(),
        64
    );

    runtime
        .component_install_blocking(&zeta_v1_path, install_at(NOW))
        .expect("install zeta");
    let upgraded = runtime
        .component_install_blocking(&main_v2_path, install_at(NOW))
        .expect("install v2");
    assert_eq!(
        upgraded
            .status
            .current
            .as_ref()
            .map(|release| release.manifest.version.as_str()),
        Some("2.0.0")
    );
    assert_eq!(
        upgraded
            .status
            .previous
            .as_ref()
            .map(|release| release.manifest.version.as_str()),
        Some("1.0.0")
    );
    assert!(upgraded.status.rollback_available);

    let listed = runtime.list_components_blocking().expect("list components");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].component_id, "com.example.zeta");
    assert_eq!(listed[1].component_id, "com.example.main");
    assert_eq!(
        runtime
            .component_status_blocking("com.example.main")
            .expect("status"),
        upgraded.status
    );

    let rolled_back = runtime
        .component_rollback_blocking("com.example.main")
        .expect("rollback");
    assert_eq!(
        rolled_back
            .current
            .as_ref()
            .map(|release| release.manifest.version.as_str()),
        Some("1.0.0")
    );
    assert_eq!(
        rolled_back
            .previous
            .as_ref()
            .map(|release| release.manifest.version.as_str()),
        Some("2.0.0")
    );

    let removed = runtime
        .component_remove_blocking("com.example.main")
        .expect("remove");
    assert!(removed.removed);
    assert!(!removed.cleanup_pending);
    assert_eq!(
        removed
            .removed_current
            .as_ref()
            .map(|manifest| manifest.version.as_str()),
        Some("1.0.0")
    );
    assert_eq!(
        removed
            .removed_previous
            .as_ref()
            .map(|manifest| manifest.version.as_str()),
        Some("2.0.0")
    );
    expect_error(
        runtime.component_status_blocking("com.example.main"),
        "STORE_COMPONENT_NOT_FOUND",
    );
    let removed_again = runtime
        .component_remove_blocking("com.example.main")
        .expect("idempotent remove");
    assert!(!removed_again.removed);
    assert!(removed_again.removed_current.is_none());
    let recovered = runtime.component_recover_blocking().expect("recover");
    assert_eq!(recovered, Default::default());

    let audit = runtime.component_audit_blocking().expect("audit");
    assert!(audit.iter().any(|event| {
        event.operation == ComponentAuditOperation::Install
            && event.outcome == ComponentAuditOutcome::Failure
            && event.error_code.as_deref() == Some("SIGNATURE_UNKNOWN_KEY")
    }));
    for operation in [
        ComponentAuditOperation::TrustImport,
        ComponentAuditOperation::Install,
        ComponentAuditOperation::Rollback,
        ComponentAuditOperation::Remove,
        ComponentAuditOperation::Recover,
    ] {
        assert!(
            audit.iter().any(|event| {
                event.operation == operation && event.outcome == ComponentAuditOutcome::Success
            }),
            "missing audit operation {operation:?}"
        );
    }
    assert_private_tree(&data_dir.join("components"));
}

#[test]
fn components_validation_rejects_tampering_undeclared_entries_traversal_and_symlinks() {
    let temporary = tempdir().expect("tempdir");
    let runtime = open_runtime(temporary.path().join("data"));
    let signer = TestSigner::new(21, "validation-key");
    runtime
        .component_trust_add_blocking(&signer.key_id, &signer.public_key_hex(), None)
        .expect("trust key");
    let data_dir = temporary.path().join("data");
    let audit_before = fs::read(data_dir.join("components").join(COMPONENT_AUDIT_FILE_NAME))
        .expect("audit before");
    let trust_before = fs::read(data_dir.join("components").join(COMPONENT_TRUST_FILE_NAME))
        .expect("trust before");

    let authentic = b"authentic payload bytes";
    let authentic_manifest = manifest("com.example.validation", "Validation", "1.0.0", authentic);
    let tampered = signed_package(
        &authentic_manifest,
        &[(PAYLOAD_PATH, b"tampered payload bytes!")],
        &signer,
        ISSUED_AT,
        EXPIRES_AT,
    );
    let report = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&tampered),
            required_at(NOW),
        )
        .expect("tampered report");
    expect_invalid(report, "PACKAGE_FILE_HASH_MISMATCH");

    let undeclared_entry = ZipEntrySpec::stored("extra.txt", b"undeclared");
    let undeclared = signed_package_options(
        &authentic_manifest,
        &[(PAYLOAD_PATH, authentic)],
        &signer,
        0,
        &[undeclared_entry],
        None,
    );
    let report = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&undeclared),
            required_at(NOW),
        )
        .expect("undeclared report");
    expect_invalid(report, "PACKAGE_UNDECLARED_ENTRY");

    let traversal = signed_package_options(
        &authentic_manifest,
        &[(PAYLOAD_PATH, authentic)],
        &signer,
        0,
        &[ZipEntrySpec::stored("../escape.txt", b"escape")],
        None,
    );
    let report = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&traversal),
            required_at(NOW),
        )
        .expect("traversal report");
    expect_invalid(report, "PATH_UNSAFE");

    let symlink_entry = ZipEntrySpec::stored("link", b"target").unix_mode(0o120777);
    let symlink_package = signed_package_options(
        &authentic_manifest,
        &[(PAYLOAD_PATH, authentic)],
        &signer,
        0,
        &[symlink_entry],
        None,
    );
    let report = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&symlink_package),
            required_at(NOW),
        )
        .expect("zip symlink report");
    expect_invalid(report, "ZIP_SPECIAL_FILE_ENTRY");

    let unsigned = unsigned_package(&authentic_manifest, &[(PAYLOAD_PATH, authentic)]);
    let report = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&unsigned),
            required_at(NOW),
        )
        .expect("unsigned report");
    expect_invalid(report, "SIGNATURE_MISSING");

    let clean = open_runtime(temporary.path().join("clean-data"));
    let clean_report = clean
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(b"not a zip"),
            required_at(NOW),
        )
        .expect("invalid zip report");
    expect_invalid(clean_report, "ZIP_TRUNCATED");
    assert!(!temporary.path().join("clean-data/components").exists());
    assert_eq!(
        fs::read(data_dir.join("components").join(COMPONENT_AUDIT_FILE_NAME)).expect("audit after"),
        audit_before
    );
    assert_eq!(
        fs::read(data_dir.join("components").join(COMPONENT_TRUST_FILE_NAME)).expect("trust after"),
        trust_before
    );
}

#[test]
fn components_package_size_bomb_and_unsafe_local_sources_are_rejected() {
    let temporary = tempdir().expect("tempdir");
    let data_dir = temporary.path().join("data");
    let runtime = open_runtime(&data_dir);
    let signer = TestSigner::new(22, "limits-key");
    runtime
        .component_trust_add_blocking(&signer.key_id, &signer.public_key_hex(), None)
        .expect("trust key");

    let bomb_payload = vec![0_u8; 2 * 1024 * 1024];
    let bomb_manifest = manifest("com.example.bomb", "Bomb", "1.0.0", &bomb_payload);
    let bomb = signed_package_options(
        &bomb_manifest,
        &[(PAYLOAD_PATH, &bomb_payload)],
        &signer,
        8,
        &[],
        None,
    );
    assert!(bomb.len() < 64 * 1024);
    let report = runtime
        .component_validate_package_blocking(ComponentPackageSource::Bytes(&bomb), required_at(NOW))
        .expect("bomb report");
    let report = expect_invalid(report, "ZIP_COMPRESSION_RATIO_EXCEEDED");
    assert_eq!(report.package_size_bytes, bomb.len() as u64);
    let bomb_path = write_package(temporary.path(), "bomb.zip", &bomb);
    expect_error(
        runtime.component_install_blocking(&bomb_path, install_at(NOW)),
        "ZIP_COMPRESSION_RATIO_EXCEEDED",
    );

    let oversized_payload = vec![0x5a_u8; 2_048];
    let oversized = package_for(
        &signer,
        "com.example.oversized",
        "Oversized",
        "1.0.0",
        &oversized_payload,
    );
    let policy = required_at(NOW).with_max_package_bytes(1_024);
    let report = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&oversized),
            policy.clone(),
        )
        .expect("oversized bytes report");
    assert_eq!(
        expect_invalid(report, "ZIP_PACKAGE_TOO_LARGE").package_size_bytes,
        oversized.len() as u64
    );
    let oversized_path = write_package(temporary.path(), "oversized.zip", &oversized);
    let report = runtime
        .component_validate_package_blocking(ComponentPackageSource::Path(&oversized_path), policy)
        .expect("oversized path report");
    expect_invalid(report, "ZIP_PACKAGE_TOO_LARGE");
    expect_error(
        runtime.component_install_blocking(
            &oversized_path,
            install_at(NOW).with_max_package_bytes(1_024),
        ),
        "ZIP_PACKAGE_TOO_LARGE",
    );

    let directory_path = temporary.path().join("package-directory");
    fs::create_dir(&directory_path).expect("package directory");
    expect_error(
        runtime.component_validate_package_blocking(
            ComponentPackageSource::Path(&directory_path),
            required_at(NOW),
        ),
        "组件包不是普通文件",
    );
    expect_error(
        runtime.component_install_blocking(&directory_path, install_at(NOW)),
        "组件包不是普通文件",
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;

        let normal_path = write_package(temporary.path(), "normal.zip", &oversized);
        let link_path = temporary.path().join("linked.zip");
        symlink(&normal_path, &link_path).expect("package symlink");
        expect_error(
            runtime.component_validate_package_blocking(
                ComponentPackageSource::Path(&link_path),
                required_at(NOW),
            ),
            "组件包路径不允许符号链接",
        );
        expect_error(
            runtime.component_install_blocking(&link_path, install_at(NOW)),
            "组件包路径不允许符号链接",
        );
    }
}

#[test]
fn components_version_policy_rejects_same_and_downgrade_but_force_checks_signatures() {
    let temporary = tempdir().expect("tempdir");
    let runtime = open_runtime(temporary.path().join("data"));
    let signer = TestSigner::new(31, "version-key");
    runtime
        .component_trust_add_blocking(&signer.key_id, &signer.public_key_hex(), None)
        .expect("trust key");
    let v1 = package_for(
        &signer,
        "com.example.versioned",
        "Versioned",
        "1.0.0",
        b"v1",
    );
    let v2 = package_for(
        &signer,
        "com.example.versioned",
        "Versioned",
        "2.0.0",
        b"v2",
    );
    let v1_path = write_package(temporary.path(), "v1.zip", &v1);
    let v2_path = write_package(temporary.path(), "v2.zip", &v2);

    let installed_v2 = runtime
        .component_install_blocking(&v2_path, install_at(NOW))
        .expect("install v2");
    let baseline = installed_v2.status.clone();
    expect_error(
        runtime.component_install_blocking(&v2_path, install_at(NOW)),
        "STORE_VERSION_ALREADY_INSTALLED",
    );
    expect_error(
        runtime.component_install_blocking(&v1_path, install_at(NOW)),
        "STORE_DOWNGRADE_NOT_ALLOWED",
    );
    assert_eq!(
        runtime
            .component_status_blocking("com.example.versioned")
            .expect("status after rejected versions"),
        baseline
    );

    let other_signer = TestSigner::new(32, "unknown-version-key");
    let untrusted_v1 = package_for(
        &other_signer,
        "com.example.versioned",
        "Versioned",
        "1.0.0",
        b"untrusted",
    );
    let untrusted_path = write_package(temporary.path(), "untrusted.zip", &untrusted_v1);
    expect_error(
        runtime.component_install_blocking(&untrusted_path, install_at(NOW).with_force(true)),
        "SIGNATURE_UNKNOWN_KEY",
    );

    let unsigned_manifest = manifest("com.example.versioned", "Versioned", "1.0.0", b"unsigned");
    let unsigned = unsigned_package(&unsigned_manifest, &[(PAYLOAD_PATH, b"unsigned")]);
    let unsigned_path = write_package(temporary.path(), "unsigned.zip", &unsigned);
    expect_error(
        runtime.component_install_blocking(&unsigned_path, install_at(NOW).with_force(true)),
        "SIGNATURE_MISSING",
    );
    assert_eq!(
        runtime
            .component_status_blocking("com.example.versioned")
            .expect("status before force"),
        baseline
    );

    let forced = runtime
        .component_install_blocking(&v1_path, install_at(NOW).with_force(true))
        .expect("forced downgrade");
    assert_eq!(
        forced
            .status
            .current
            .as_ref()
            .map(|release| release.manifest.version.as_str()),
        Some("1.0.0")
    );
    assert_eq!(
        forced
            .status
            .previous
            .as_ref()
            .map(|release| release.manifest.version.as_str()),
        Some("2.0.0")
    );
}

#[test]
fn components_allow_untrusted_requires_explicit_flag_and_is_audited() {
    let temporary = tempdir().expect("tempdir");
    let runtime = open_runtime(temporary.path().join("data"));
    let payload = b"development build";
    let manifest = manifest("com.example.dev", "Dev Build", "1.0.0", payload);
    let unsigned = unsigned_package(&manifest, &[(PAYLOAD_PATH, payload)]);
    let unsigned_path = write_package(temporary.path(), "dev.zip", &unsigned);

    expect_error(
        runtime.component_install_blocking(&unsigned_path, install_at(NOW)),
        "SIGNATURE_MISSING",
    );
    let report = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&unsigned),
            required_at(NOW),
        )
        .expect("default unsigned report");
    expect_invalid(report, "SIGNATURE_MISSING");

    let report = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&unsigned),
            ComponentTrustPolicy::allow_untrusted().at(NOW),
        )
        .expect("allowed unsigned report");
    assert!(report.valid);
    assert!(!report.signature_required);
    assert!(!report.signature_verified);
    assert!(report.signature.is_none());

    let installed = runtime
        .component_install_blocking(&unsigned_path, install_at(NOW).with_allow_untrusted(true))
        .expect("install unsigned override");
    assert!(installed.untrusted_override);
    assert_eq!(
        installed
            .status
            .current
            .as_ref()
            .map(|release| release.manifest.version.as_str()),
        Some("1.0.0")
    );
    let audit = runtime.component_audit_blocking().expect("audit");
    assert!(audit.iter().any(|event| {
        event.operation == ComponentAuditOperation::Install
            && event.outcome == ComponentAuditOutcome::Success
            && event.untrusted_override
    }));

    let unknown_signer = TestSigner::new(41, "not-trusted");
    let signed_unknown = package_for(
        &unknown_signer,
        "com.example.signed-dev",
        "Signed Dev",
        "1.0.0",
        b"signed but untrusted",
    );
    let report = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&signed_unknown),
            ComponentTrustPolicy::allow_untrusted().at(NOW),
        )
        .expect("untrusted signature report");
    expect_invalid(report, "SIGNATURE_UNKNOWN_KEY");
    let unknown_path = write_package(temporary.path(), "signed-dev.zip", &signed_unknown);
    expect_error(
        runtime
            .component_install_blocking(&unknown_path, install_at(NOW).with_allow_untrusted(true)),
        "SIGNATURE_UNKNOWN_KEY",
    );
}

#[test]
fn components_signature_validation_rejects_unknown_expired_revoked_and_tampered() {
    let temporary = tempdir().expect("tempdir");
    let runtime = open_runtime(temporary.path().join("data"));
    let signer = TestSigner::new(51, "signature-key");
    let payload = b"signed content";
    let base_manifest = manifest("com.example.signature", "Signature", "1.0.0", payload);
    let package = signed_package(
        &base_manifest,
        &[(PAYLOAD_PATH, payload)],
        &signer,
        ISSUED_AT,
        EXPIRES_AT,
    );

    let report = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&package),
            required_at(NOW),
        )
        .expect("unknown key report");
    expect_invalid(report, "SIGNATURE_UNKNOWN_KEY");

    runtime
        .component_trust_add_blocking(&signer.key_id, &signer.public_key_hex(), None)
        .expect("trust key");
    let valid = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&package),
            required_at(NOW),
        )
        .expect("valid report");
    assert!(valid.valid);
    assert_eq!(
        valid.signature.as_ref().map(|value| value.issued_at),
        Some(ISSUED_AT)
    );
    assert_eq!(
        valid.signature.as_ref().map(|value| value.expires_at),
        Some(EXPIRES_AT)
    );

    let expired = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&package),
            required_at(EXPIRES_AT),
        )
        .expect("expired report");
    expect_invalid(expired, "SIGNATURE_EXPIRED");
    let not_yet_valid = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&package),
            required_at(ISSUED_AT - 1),
        )
        .expect("not yet valid report");
    expect_invalid(not_yet_valid, "SIGNATURE_NOT_YET_VALID");

    let signed_manifest = manifest("com.example.signature", "Signature", "1.0.1", payload);
    let signed_raw = signed_manifest.to_json().expect("signed raw");
    let included_raw = base_manifest.to_json().expect("included raw");
    let mismatched_signature = signature_json(&signer, &signed_raw, ISSUED_AT, EXPIRES_AT, None);
    let mismatched = build_zip(&[
        ZipEntrySpec::stored("manifest.json", &included_raw),
        ZipEntrySpec::stored("signature.json", &mismatched_signature),
        ZipEntrySpec::stored(PAYLOAD_PATH, payload),
    ]);
    let report = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&mismatched),
            required_at(NOW),
        )
        .expect("mismatched signature report");
    expect_invalid(report, "SIGNATURE_INVALID");

    let envelope_revoked = signed_package_options(
        &base_manifest,
        &[(PAYLOAD_PATH, payload)],
        &signer,
        0,
        &[],
        Some("signature revoked in envelope"),
    );
    let report = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&envelope_revoked),
            required_at(NOW),
        )
        .expect("envelope revoked report");
    expect_invalid(report, "SIGNATURE_REVOKED");

    runtime
        .component_trust_revoke_blocking(&signer.key_id, Some("test revocation"))
        .expect("revoke key");
    let report = runtime
        .component_validate_package_blocking(
            ComponentPackageSource::Bytes(&package),
            required_at(NOW),
        )
        .expect("revoked key report");
    expect_invalid(report, "TRUST_KEY_REVOKED");
}

#[test]
fn components_trust_registry_validates_round_trips_redacts_and_rejects_corruption() {
    let temporary = tempdir().expect("tempdir");
    let data_dir = temporary.path().join("data");
    let runtime = open_runtime(&data_dir);
    let signer = TestSigner::new(61, "registry-key");
    let public_key = signer.public_key_hex();

    let empty = runtime
        .component_trust_store_blocking()
        .expect("default trust");
    assert_eq!(empty.schema_version, COMPONENT_TRUST_SCHEMA_VERSION);
    assert!(empty.keys.is_empty());
    assert!(empty.revocations.is_empty());

    let added = runtime
        .component_trust_add_blocking(&signer.key_id, &public_key, Some("release key"))
        .expect("add key");
    assert_eq!(added.keys.len(), 1);
    assert_eq!(added.keys[0].public_key, public_key);
    assert!(!format!("{added:?}").contains(&public_key));
    assert!(!format!("{:?}", added.keys[0]).contains(&public_key));
    assert_eq!(
        serde_json::from_str::<Value>(
            &runtime
                .component_trust_export_blocking()
                .expect("export trust")
        )
        .expect("export JSON")["schema_version"],
        COMPONENT_TRUST_SCHEMA_VERSION
    );

    expect_error(
        runtime.component_trust_add_blocking(&signer.key_id, &public_key, None),
        "TRUST_DUPLICATE_KEY",
    );
    expect_error(
        runtime.component_trust_import_blocking(&trust_bundle(&signer)),
        "TRUST_DUPLICATE_KEY",
    );
    let bad_encoding = json!({
        "schema_version": 1,
        "keys": [{"key_id": "bad-encoding", "public_key": "zz", "public_key_encoding": "hex"}],
        "revocations": [],
    });
    expect_error(
        runtime.component_trust_import_blocking(&bad_encoding.to_string()),
        "ENCODING_INVALID_HEX",
    );
    let private_material = json!({
        "schema_version": 1,
        "keys": [{
            "key_id": "private-material",
            "public_key": public_key,
            "public_key_encoding": "hex",
            "private_key": "must-not-be-accepted",
        }],
        "revocations": [],
    });
    expect_error(
        runtime.component_trust_import_blocking(&private_material.to_string()),
        "TRUST_INVALID_JSON",
    );
    expect_error(
        runtime
            .component_trust_import_blocking(r#"{"schema_version":2,"keys":[],"revocations":[]}"#),
        "TRUST_UNSUPPORTED_SCHEMA",
    );
    let oversized = " ".repeat(1024 * 1024 + 1);
    expect_error(
        runtime.component_trust_import_blocking(&oversized),
        "TRUST_INVALID_JSON",
    );

    let removed = runtime
        .component_trust_remove_blocking(&signer.key_id)
        .expect("remove key");
    assert!(removed.keys.is_empty());
    let removed_again = runtime
        .component_trust_remove_blocking(&signer.key_id)
        .expect("idempotent remove key");
    assert!(removed_again.keys.is_empty());

    runtime
        .component_trust_add_blocking(&signer.key_id, &public_key, None)
        .expect("re-add key");
    let revoked = runtime
        .component_trust_revoke_blocking(&signer.key_id, Some("compromised"))
        .expect("revoke");
    assert_eq!(revoked.revocations.len(), 1);
    assert_eq!(
        revoked.revocations[0].reason.as_deref(),
        Some("compromised")
    );
    let revoked_again = runtime
        .component_trust_revoke_blocking(&signer.key_id, Some("compromised"))
        .expect("idempotent revoke");
    assert_eq!(revoked_again.revocations.len(), 1);
    let cleared = runtime
        .component_trust_remove_blocking(&signer.key_id)
        .expect("remove revoked key");
    assert!(cleared.keys.is_empty());
    assert!(cleared.revocations.is_empty());

    let trust_path = data_dir.join("components").join(COMPONENT_TRUST_FILE_NAME);
    fs::write(&trust_path, b"{broken trust JSON").expect("corrupt trust");
    expect_error(
        runtime.component_trust_store_blocking(),
        "TRUST_INVALID_JSON",
    );
    expect_error(
        runtime.component_trust_export_blocking(),
        "TRUST_INVALID_JSON",
    );
    expect_error(
        runtime.component_trust_add_blocking(&signer.key_id, &public_key, None),
        "TRUST_INVALID_JSON",
    );
    assert_eq!(
        fs::read(&trust_path).expect("corrupt trust preserved"),
        b"{broken trust JSON"
    );

    fs::write(&trust_path, vec![b' '; 1024 * 1024 + 1]).expect("oversized trust");
    expect_error(
        runtime.component_trust_store_blocking(),
        "TRUST_INVALID_JSON",
    );
}

#[test]
fn components_failed_install_preserves_existing_release_and_cleans_staging() {
    let temporary = tempdir().expect("tempdir");
    let data_dir = temporary.path().join("data");
    let runtime = open_runtime(&data_dir);
    let signer = TestSigner::new(71, "preserve-key");
    runtime
        .component_trust_add_blocking(&signer.key_id, &signer.public_key_hex(), None)
        .expect("trust key");
    let v2 = package_for(
        &signer,
        "com.example.preserve",
        "Preserve",
        "2.0.0",
        b"working v2",
    );
    let v2_path = write_package(temporary.path(), "preserve-v2.zip", &v2);
    let installed = runtime
        .component_install_blocking(&v2_path, install_at(NOW))
        .expect("install v2");
    let component_dir = component_dir(&data_dir, "com.example.preserve");
    let state_path = component_dir.join("state.json");
    let state_before = fs::read(&state_path).expect("state before");
    let generation = installed
        .status
        .current
        .as_ref()
        .expect("current")
        .generation
        .clone();

    let v3_manifest = manifest(
        "com.example.preserve",
        "Preserve",
        "3.0.0",
        b"expected v3 bytes",
    );
    let tampered = signed_package(
        &v3_manifest,
        &[(PAYLOAD_PATH, b"tampered v3 bytes")],
        &signer,
        ISSUED_AT,
        EXPIRES_AT,
    );
    let tampered_path = write_package(temporary.path(), "preserve-v3.zip", &tampered);
    expect_error(
        runtime.component_install_blocking(&tampered_path, install_at(NOW)),
        "PACKAGE_FILE_HASH_MISMATCH",
    );

    assert_eq!(fs::read(&state_path).expect("state after"), state_before);
    let status = runtime
        .component_status_blocking("com.example.preserve")
        .expect("status");
    assert_eq!(
        status
            .current
            .as_ref()
            .map(|release| release.generation.as_str()),
        Some(generation.as_str())
    );
    assert!(status.previous.is_none());
    let releases = component_dir.join("releases");
    let release_entries = fs::read_dir(&releases)
        .expect("releases")
        .collect::<Result<Vec<_>, _>>()
        .expect("release entries");
    assert_eq!(release_entries.len(), 1);
    assert_eq!(
        release_entries[0]
            .file_name()
            .to_str()
            .expect("generation name"),
        generation
    );
    assert_eq!(
        fs::read_dir(component_dir.join("staging"))
            .expect("staging")
            .count(),
        0
    );
    let audit = runtime.component_audit_blocking().expect("audit");
    assert!(audit.iter().any(|event| {
        event.operation == ComponentAuditOperation::Install
            && event.outcome == ComponentAuditOutcome::Failure
            && event.error_code.as_deref() == Some("PACKAGE_FILE_HASH_MISMATCH")
    }));
}

#[test]
fn components_audit_log_rolls_over_and_redacts_paths_content_and_public_keys() {
    let temporary = tempdir().expect("tempdir");
    let data_dir = temporary.path().join("data");
    let runtime = open_runtime(&data_dir);
    let component_root = data_dir.join("components");
    fs::create_dir_all(&component_root).expect("component root");
    let seeded_events = (0..COMPONENT_AUDIT_MAX_ENTRIES)
        .map(|timestamp| ComponentAuditEvent {
            timestamp: timestamp as u64,
            operation: ComponentAuditOperation::Recover,
            outcome: ComponentAuditOutcome::Success,
            component_id: Some("seed-id".to_owned()),
            version: None,
            key_id: None,
            error_code: None,
            untrusted_override: false,
        })
        .collect::<Vec<_>>();
    let seeded_document = json!({
        "schema_version": COMPONENT_AUDIT_SCHEMA_VERSION,
        "events": seeded_events,
    });
    fs::write(
        component_root.join(COMPONENT_AUDIT_FILE_NAME),
        serde_json::to_vec(&seeded_document).expect("seed audit"),
    )
    .expect("write seeded audit");

    runtime.component_recover_blocking().expect("recover");
    let after_recover = runtime.component_audit_blocking().expect("audit");
    assert_eq!(after_recover.len(), COMPONENT_AUDIT_MAX_ENTRIES);
    assert_eq!(after_recover.first().map(|event| event.timestamp), Some(1));
    assert!(after_recover.last().expect("last").timestamp >= 512);

    let signer = TestSigner::new(81, "audit-key");
    let public_key = signer.public_key_hex();
    runtime
        .component_trust_add_blocking(&signer.key_id, &public_key, Some("audit test"))
        .expect("trust key");

    let secret_path_component = "COMPONENT_PATH_SECRET_8472";
    let secret_body = "PACKAGE_BODY_SECRET_5391";
    let secret_directory = temporary.path().join(secret_path_component);
    fs::create_dir(&secret_directory).expect("secret dir");
    let invalid_package = write_package(
        &secret_directory,
        "invalid-package.zip",
        secret_body.as_bytes(),
    );
    expect_error(
        runtime.component_install_blocking(&invalid_package, install_at(NOW)),
        "ZIP_INVALID",
    );

    let audit = runtime
        .component_audit_blocking()
        .expect("audit after failure");
    assert_eq!(audit.len(), COMPONENT_AUDIT_MAX_ENTRIES);
    assert!(audit.iter().any(|event| {
        event.operation == ComponentAuditOperation::Install
            && event.outcome == ComponentAuditOutcome::Failure
            && event.error_code.as_deref() == Some("ZIP_INVALID")
    }));
    let audit_json =
        fs::read_to_string(component_root.join(COMPONENT_AUDIT_FILE_NAME)).expect("audit JSON");
    assert!(!audit_json.contains(secret_path_component));
    assert!(!audit_json.contains(secret_body));
    assert!(!audit_json.contains(&temporary.path().to_string_lossy().to_string()));
    assert!(!audit_json.contains(&public_key));
    assert!(!audit_json.contains("private_key"));

    let cleared = runtime
        .component_clear_audit_blocking()
        .expect("clear audit");
    assert_eq!(cleared, COMPONENT_AUDIT_MAX_ENTRIES);
    assert!(
        runtime
            .component_audit_blocking()
            .expect("empty audit")
            .is_empty()
    );
    let empty_document: Value = serde_json::from_slice(
        &fs::read(component_root.join(COMPONENT_AUDIT_FILE_NAME)).expect("empty audit file"),
    )
    .expect("empty audit JSON");
    assert_eq!(
        empty_document["schema_version"],
        COMPONENT_AUDIT_SCHEMA_VERSION
    );
    assert_eq!(
        empty_document["events"].as_array().expect("events").len(),
        0
    );
}

#[test]
fn components_locked_workspace_and_busy_locks_fail_safely() {
    let temporary = tempdir().expect("tempdir");
    let locked_data = temporary.path().join("locked-data");
    fs::create_dir_all(&locked_data).expect("locked dir");
    fs::write(
        locked_data.join("orbit-data.json"),
        r#"{"passwordHash":"test-password-hash"}"#,
    )
    .expect("legacy locked workspace");
    let locked = open_runtime(&locked_data);
    assert!(locked.status().expect("status").is_locked());
    let package_path = write_package(temporary.path(), "locked.zip", b"not relevant");
    assert!(matches!(
        locked.list_components_blocking(),
        Err(RuntimeError::Locked)
    ));
    assert!(matches!(
        locked.component_status_blocking("com.example.locked"),
        Err(RuntimeError::Locked)
    ));
    assert!(matches!(
        locked.component_recover_blocking(),
        Err(RuntimeError::Locked)
    ));
    assert!(matches!(
        locked.component_trust_store_blocking(),
        Err(RuntimeError::Locked)
    ));
    assert!(matches!(
        locked.component_audit_blocking(),
        Err(RuntimeError::Locked)
    ));
    assert!(matches!(
        locked.component_validate_package_blocking(
            ComponentPackageSource::Bytes(b"bytes"),
            required_at(NOW),
        ),
        Err(RuntimeError::Locked)
    ));
    assert!(matches!(
        locked.component_install_blocking(&package_path, install_at(NOW)),
        Err(RuntimeError::Locked)
    ));
    assert!(matches!(
        locked.component_check_updates_blocking(),
        Err(RuntimeError::Locked)
    ));
    assert!(!locked_data.join("components").exists());

    let data_dir = temporary.path().join("busy-data");
    let runtime = open_runtime(&data_dir);
    runtime
        .component_recover_blocking()
        .expect("initial recover");
    let root = data_dir.join("components");
    let runtime_lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.join(COMPONENT_RUNTIME_LOCK_FILE_NAME))
        .expect("runtime lock file");
    runtime_lock.try_lock().expect("hold runtime lock");
    let error = expect_error(
        runtime.component_recover_blocking(),
        "COMPONENT_STORE_LOCK_BUSY",
    );
    assert!(matches!(error, RuntimeError::InvalidArgument(_)));
    drop(runtime_lock);
    runtime
        .component_recover_blocking()
        .expect("recover after lock");

    let store_lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.join(".lock"))
        .expect("store lock file");
    store_lock.try_lock().expect("hold store lock");
    let error = expect_error(
        runtime.component_recover_blocking(),
        "COMPONENT_STORE_LOCK_BUSY",
    );
    assert!(matches!(error, RuntimeError::InvalidArgument(_)));
    drop(store_lock);
    runtime
        .component_recover_blocking()
        .expect("recover after store lock");
}

#[test]
fn components_state_trust_audit_and_permissions_persist_across_reopen() {
    let temporary = tempdir().expect("tempdir");
    let data_dir = temporary.path().join("data");
    let runtime = open_runtime(&data_dir);
    let signer = TestSigner::new(91, "persistent-key");
    runtime
        .component_trust_add_blocking(&signer.key_id, &signer.public_key_hex(), Some("persistent"))
        .expect("trust key");
    let v1 = package_for(
        &signer,
        "com.example.persistent",
        "Persistent",
        "1.0.0",
        b"persistent v1",
    );
    let v2 = package_for(
        &signer,
        "com.example.persistent",
        "Persistent",
        "2.0.0",
        b"persistent v2",
    );
    let v1_path = write_package(temporary.path(), "persistent-v1.zip", &v1);
    let v2_path = write_package(temporary.path(), "persistent-v2.zip", &v2);
    runtime
        .component_install_blocking(&v1_path, install_at(NOW))
        .expect("install v1");
    let installed = runtime
        .component_install_blocking(&v2_path, install_at(NOW))
        .expect("install v2");
    let expected_digest = installed
        .status
        .current
        .as_ref()
        .expect("current")
        .manifest_digest
        .clone();
    drop(runtime);

    let root = data_dir.join("components");
    assert_private_tree(&root);
    let trust_document: Value =
        serde_json::from_slice(&fs::read(root.join(COMPONENT_TRUST_FILE_NAME)).expect("trust"))
            .expect("trust JSON");
    assert_eq!(
        trust_document["schema_version"],
        COMPONENT_TRUST_SCHEMA_VERSION
    );
    let audit_document: Value =
        serde_json::from_slice(&fs::read(root.join(COMPONENT_AUDIT_FILE_NAME)).expect("audit"))
            .expect("audit JSON");
    assert_eq!(
        audit_document["schema_version"],
        COMPONENT_AUDIT_SCHEMA_VERSION
    );

    let reopened = open_runtime(&data_dir);
    let listed = reopened.list_components_blocking().expect("list reopened");
    assert_eq!(listed.len(), 1);
    let status = &listed[0];
    assert_eq!(
        status
            .current
            .as_ref()
            .map(|release| release.manifest.version.as_str()),
        Some("2.0.0")
    );
    assert_eq!(
        status
            .previous
            .as_ref()
            .map(|release| release.manifest.version.as_str()),
        Some("1.0.0")
    );
    assert_eq!(
        status
            .current
            .as_ref()
            .map(|release| release.manifest_digest.as_str()),
        Some(expected_digest.as_str())
    );
    let trust = reopened
        .component_trust_store_blocking()
        .expect("trust reopened");
    assert_eq!(trust.keys.len(), 1);
    assert_eq!(trust.keys[0].key_id, signer.key_id);
    let audit = reopened.component_audit_blocking().expect("audit reopened");
    assert!(audit.len() >= 3);

    let isolated = open_runtime(temporary.path().join("isolated-data"));
    assert!(
        isolated
            .list_components_blocking()
            .expect("isolated list")
            .is_empty()
    );
}

#[test]
fn components_corrupt_installed_metadata_returns_stable_errors_without_crashing() {
    let temporary = tempdir().expect("tempdir");
    let data_dir = temporary.path().join("data");
    let runtime = open_runtime(&data_dir);
    let signer = TestSigner::new(101, "corrupt-key");
    runtime
        .component_trust_add_blocking(&signer.key_id, &signer.public_key_hex(), None)
        .expect("trust key");
    let package = package_for(
        &signer,
        "com.example.corrupt",
        "Corrupt",
        "1.0.0",
        b"valid payload",
    );
    let package_path = write_package(temporary.path(), "corrupt-component.zip", &package);
    runtime
        .component_install_blocking(&package_path, install_at(NOW))
        .expect("install");
    let component_dir = component_dir(&data_dir, "com.example.corrupt");
    let state_path = component_dir.join("state.json");
    fs::write(&state_path, b"{broken state").expect("corrupt state");

    let status_error = expect_error(
        runtime.component_status_blocking("com.example.corrupt"),
        "STORE_INVALID_STATE",
    );
    assert!(matches!(status_error, RuntimeError::Internal(_)));
    expect_error(runtime.list_components_blocking(), "STORE_INVALID_STATE");
    expect_error(runtime.component_recover_blocking(), "STORE_INVALID_STATE");
    assert_eq!(
        fs::read(&state_path).expect("state preserved"),
        b"{broken state"
    );
    let audit = runtime.component_audit_blocking().expect("audit");
    assert!(audit.iter().any(|event| {
        event.operation == ComponentAuditOperation::Recover
            && event.outcome == ComponentAuditOutcome::Failure
            && event.error_code.as_deref() == Some("STORE_INVALID_STATE")
    }));
}

#[test]
fn components_offline_update_checks_classify_versions_without_installing_anything() {
    let temporary = tempdir().expect("tempdir");
    let data_dir = temporary.path().join("data");
    let runtime = open_runtime(&data_dir);
    let signer = TestSigner::new(111, "update-key");
    runtime
        .component_trust_add_blocking(&signer.key_id, &signer.public_key_hex(), None)
        .expect("trust key");
    let alpha = package_for(&signer, "com.example.alpha", "Alpha", "2.0.0", b"alpha 2");
    let beta = package_for(&signer, "com.example.beta", "Beta", "2.0.0", b"beta 2");
    let alpha_path = write_package(temporary.path(), "alpha.zip", &alpha);
    let beta_path = write_package(temporary.path(), "beta.zip", &beta);
    runtime
        .component_install_blocking(&alpha_path, install_at(NOW))
        .expect("install alpha");
    runtime
        .component_install_blocking(&beta_path, install_at(NOW))
        .expect("install beta");

    let index_path = data_dir.join("components").join("index.json");
    let index = json!({
        "schema_version": 1,
        "components": [
            {"id": "com.example.alpha", "name": "Alpha Next", "version": "3.0.0"},
            {"id": "com.example.beta", "name": "Beta", "version": "1.0.0"},
            {"id": "com.example.missing", "name": "Missing", "version": "1.0.0"},
        ],
    });
    let index_bytes = serde_json::to_vec_pretty(&index).expect("index bytes");
    fs::write(&index_path, &index_bytes).expect("write index");

    let checks = runtime
        .component_check_updates_blocking()
        .expect("local update check");
    assert_eq!(checks.len(), 3);
    assert_eq!(checks[0].component_id, "com.example.alpha");
    assert_eq!(checks[0].status, ComponentUpdateStatus::UpdateAvailable);
    assert_eq!(checks[0].installed_version.as_deref(), Some("2.0.0"));
    assert_eq!(checks[0].candidate_version, "3.0.0");
    assert_eq!(checks[0].name.as_deref(), Some("Alpha Next"));
    assert_eq!(checks[1].component_id, "com.example.beta");
    assert_eq!(checks[1].status, ComponentUpdateStatus::DowngradeRejected);
    assert_eq!(checks[2].component_id, "com.example.missing");
    assert_eq!(checks[2].status, ComponentUpdateStatus::UnknownComponent);
    assert!(checks[2].installed_version.is_none());
    assert_eq!(fs::read(&index_path).expect("index unchanged"), index_bytes);
    assert_eq!(
        runtime
            .component_status_blocking("com.example.alpha")
            .expect("alpha still installed")
            .current
            .as_ref()
            .map(|release| release.manifest.version.as_str()),
        Some("2.0.0")
    );

    let alpha_manifest = runtime
        .component_status_blocking("com.example.alpha")
        .expect("alpha status")
        .current
        .expect("alpha current")
        .manifest;
    let beta_manifest = runtime
        .component_status_blocking("com.example.beta")
        .expect("beta status")
        .current
        .expect("beta current")
        .manifest;
    let manifests: Vec<ComponentManifestInfo> = vec![alpha_manifest, beta_manifest];
    let from_manifests = runtime
        .component_check_updates_for_manifests_blocking(&manifests)
        .expect("manifest update check");
    assert_eq!(from_manifests.len(), 2);
    assert!(
        from_manifests
            .iter()
            .all(|check| check.status == ComponentUpdateStatus::UpToDate)
    );

    fs::write(&index_path, b"{broken").expect("corrupt index");
    expect_error(
        runtime.component_check_updates_blocking(),
        "COMPONENT_INDEX_INVALID_JSON",
    );
    fs::remove_file(&index_path).expect("remove index");
    expect_error(
        runtime.component_check_updates_blocking(),
        "COMPONENT_INDEX_NOT_FOUND",
    );
}
