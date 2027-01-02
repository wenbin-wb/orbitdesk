use std::fs;

use crate::error::ComponentError;
use crate::limits::ComponentLimits;
use crate::path::PathViolation;
use crate::signature::TrustStore;
use crate::tests::support::{
    TestZip, ZipEntrySpec, manifest_for, package, sha256_hex, signed_package, test_signer,
    trust_with,
};
use crate::verify::{SignaturePolicy, VerificationPolicy, verify_package, verify_package_internal};

fn unsigned_policy() -> VerificationPolicy {
    VerificationPolicy::optional(1_500)
}

#[test]
fn verifies_stored_package_and_reports_exact_structure() {
    let files: [(&str, &[u8]); 3] = [
        ("bin/tool", b"#!/not-executed\n"),
        ("assets/config.json", br#"{"offline":true}"#),
        ("assets/empty.txt", b""),
    ];
    let manifest = manifest_for("com.example.stored", "1.0.0", &files, "bin/tool");
    let archive = package(&manifest, &files, 0, false);
    let report = verify_package(&archive, None, &unsigned_policy()).expect("verify");

    assert_eq!(report.manifest, manifest);
    assert_eq!(report.file_count, 3);
    assert_eq!(
        report.total_uncompressed_bytes,
        files.iter().map(|(_, data)| data.len() as u64).sum::<u64>()
    );
    assert_eq!(report.package_size_bytes, archive.len() as u64);
    assert!(!report.is_signed());
}

#[test]
fn verifies_deflate_and_data_descriptors_with_and_without_signature_marker() {
    let files: [(&str, &[u8]); 2] = [
        (
            "lib/plugin.bin",
            b"compressible compressible compressible payload",
        ),
        ("README.txt", b"hello offline component"),
    ];
    let manifest = manifest_for("com.example.deflate", "1.0.0", &files, "lib/plugin.bin");

    for signed_descriptor in [true, false] {
        let manifest_raw = manifest.to_json().expect("manifest JSON");
        let mut entries = vec![ZipEntrySpec::new("manifest.json", &manifest_raw, 8)];
        for (path, bytes) in files {
            entries.push(ZipEntrySpec::new(path, bytes, 8));
        }
        for entry in &mut entries {
            entry.descriptor = true;
            entry.descriptor_signature = signed_descriptor;
        }
        let archive = TestZip::new(entries).build();
        let report = verify_package(&archive, None, &unsigned_policy()).expect("verify deflate");
        assert_eq!(report.manifest, manifest);
        assert_eq!(report.file_count, 2);
    }
}

#[test]
fn signed_package_verifies_expiry_window_and_extracts_only_payload() {
    let signer = test_signer(21, "release-package");
    let trust = trust_with(&signer);
    let files: [(&str, &[u8]); 2] = [
        ("bin/app", b"stored bytes"),
        ("share/data.txt", b"nested content"),
    ];
    let manifest = manifest_for("com.example.signed", "2.0.0", &files, "bin/app");
    let archive = signed_package(&manifest, &files, &signer, 1_000, 2_000, 8, true);
    let policy = VerificationPolicy::required(1_500);
    let report = verify_package(&archive, Some(&trust), &policy).expect("verify signed");
    assert!(report.is_signed());
    assert_eq!(
        report
            .signature
            .as_ref()
            .map(|signature| signature.key_id.as_str()),
        Some("release-package")
    );

    let destination = tempfile::tempdir().expect("tempdir");
    let extracted =
        verify_package_internal(&archive, Some(&trust), &policy, Some(destination.path()))
            .expect("extract");
    assert_eq!(extracted.manifest, manifest);
    assert_eq!(
        fs::read(destination.path().join("bin/app")).expect("payload"),
        files[0].1
    );
    assert_eq!(
        fs::read(destination.path().join("share/data.txt")).expect("payload"),
        files[1].1
    );
    assert!(!destination.path().join("manifest.json").exists());
    assert!(!destination.path().join("signature.json").exists());
}

#[test]
fn package_enforces_signature_policy_and_trust_presence() {
    let signer = test_signer(22, "release-policy");
    let trust = trust_with(&signer);
    let files: [(&str, &[u8]); 1] = [("a.bin", b"content")];
    let manifest = manifest_for("com.example.policy", "1.0.0", &files, "a.bin");
    let unsigned = package(&manifest, &files, 0, false);
    let signed = signed_package(&manifest, &files, &signer, 10, 20, 0, false);

    assert_eq!(
        verify_package(&unsigned, Some(&trust), &VerificationPolicy::required(15)),
        Err(ComponentError::MissingSignature)
    );
    assert_eq!(
        verify_package(&signed, None, &VerificationPolicy::required(15)),
        Err(ComponentError::TrustStoreRequired)
    );
    assert_eq!(
        verify_package(&signed, Some(&trust), &VerificationPolicy::required(20)),
        Err(ComponentError::SignatureExpired)
    );
    assert!(verify_package(&signed, Some(&trust), &VerificationPolicy::required(19)).is_ok());
}

#[test]
fn signed_package_rejects_payload_and_manifest_hash_tampering() {
    let signer = test_signer(23, "release-tamper");
    let trust = trust_with(&signer);
    let files: [(&str, &[u8]); 1] = [("payload.bin", b"authentic payload")];
    let manifest = manifest_for("com.example.tamper", "1.0.0", &files, "payload.bin");
    let altered_payload: [(&str, &[u8]); 1] = [("payload.bin", b"tampered payloads")];
    let archive = signed_package(&manifest, &altered_payload, &signer, 10, 20, 0, false);
    assert_eq!(
        verify_package(&archive, Some(&trust), &VerificationPolicy::required(15)),
        Err(ComponentError::FileHashMismatch)
    );

    let mut wrong_manifest = manifest.clone();
    wrong_manifest.files[0].sha256 = sha256_hex(b"some other content");
    let archive = signed_package(&wrong_manifest, &files, &signer, 10, 20, 0, false);
    assert_eq!(
        verify_package(&archive, Some(&trust), &VerificationPolicy::required(15)),
        Err(ComponentError::FileHashMismatch)
    );
}

#[test]
fn crc_and_size_mismatches_are_rejected() {
    let data = b"payload for crc checks";
    let manifest = manifest_for("com.example.crc", "1.0.0", &[("a.bin", data)], "a.bin");
    let manifest_raw = manifest.to_json().expect("manifest JSON");

    let mut payload = ZipEntrySpec::new("a.bin", data, 0);
    payload.central_crc_override = Some(0);
    let archive = TestZip::new(vec![
        ZipEntrySpec::new("manifest.json", &manifest_raw, 0),
        payload,
    ])
    .build();
    assert_eq!(
        verify_package(&archive, None, &unsigned_policy()),
        Err(ComponentError::CrcMismatch)
    );

    let mut payload = ZipEntrySpec::new("a.bin", data, 0);
    payload.local_crc_override = Some(0);
    let archive = TestZip::new(vec![
        ZipEntrySpec::new("manifest.json", &manifest_raw, 0),
        payload,
    ])
    .build();
    assert_eq!(
        verify_package(&archive, None, &unsigned_policy()),
        Err(ComponentError::LocalHeaderMismatch)
    );

    let mut forged_manifest = manifest.clone();
    forged_manifest.files[0].size = 4;
    let forged_raw = forged_manifest.to_json().expect("manifest JSON");
    let mut payload = ZipEntrySpec::new("a.bin", data, 8);
    payload.uncompressed_size_override = Some(4);
    let archive = TestZip::new(vec![
        ZipEntrySpec::new("manifest.json", &forged_raw, 0),
        payload,
    ])
    .build();
    assert_eq!(
        verify_package(&archive, None, &unsigned_policy()),
        Err(ComponentError::SizeMismatch)
    );

    let mut payload = ZipEntrySpec::new("a.bin", data, 0);
    payload.uncompressed_size_override = Some(4);
    let archive = TestZip::new(vec![
        ZipEntrySpec::new("manifest.json", &forged_raw, 0),
        payload,
    ])
    .build();
    assert_eq!(
        verify_package(&archive, None, &unsigned_policy()),
        Err(ComponentError::FileSizeMismatch)
    );
}

#[test]
fn duplicate_paths_traversal_directories_symlinks_and_special_files_are_rejected() {
    let files: [(&str, &[u8]); 1] = [("normal.txt", b"ok")];
    let manifest = manifest_for("com.example.hostile", "1.0.0", &files, "normal.txt");
    let manifest_raw = manifest.to_json().expect("manifest JSON");
    let base_manifest = || ZipEntrySpec::new("manifest.json", &manifest_raw, 0);
    let base_payload = || ZipEntrySpec::new("normal.txt", b"ok", 0);

    let duplicate = TestZip::new(vec![
        base_manifest(),
        base_payload(),
        ZipEntrySpec::new("extra.txt", b"a", 0),
        ZipEntrySpec::new("extra.txt", b"b", 0),
    ])
    .build();
    assert_eq!(
        verify_package(&duplicate, None, &unsigned_policy()),
        Err(ComponentError::DuplicateArchiveEntry)
    );

    let traversal = TestZip::new(vec![
        base_manifest(),
        base_payload(),
        ZipEntrySpec::new("../escape.txt", b"x", 0),
    ])
    .build();
    assert_eq!(
        verify_package(&traversal, None, &unsigned_policy()),
        Err(ComponentError::UnsafePath(PathViolation::ParentTraversal))
    );

    let directory = TestZip::new(vec![
        base_manifest(),
        base_payload(),
        ZipEntrySpec::new("nested/", b"", 0).unix_mode(0o040755),
    ])
    .build();
    assert_eq!(
        verify_package(&directory, None, &unsigned_policy()),
        Err(ComponentError::DirectoryEntry)
    );

    let symlink = TestZip::new(vec![
        base_manifest(),
        base_payload(),
        ZipEntrySpec::new("link", b"target", 0).unix_mode(0o120777),
    ])
    .build();
    assert_eq!(
        verify_package(&symlink, None, &unsigned_policy()),
        Err(ComponentError::SpecialFileEntry)
    );

    let fifo = TestZip::new(vec![
        base_manifest(),
        base_payload(),
        ZipEntrySpec::new("pipe", b"", 0).unix_mode(0o010644),
    ])
    .build();
    assert_eq!(
        verify_package(&fifo, None, &unsigned_policy()),
        Err(ComponentError::SpecialFileEntry)
    );
}

#[test]
fn encryption_unsupported_methods_and_filename_encodings_are_rejected() {
    let files: [(&str, &[u8]); 1] = [("normal.txt", b"ok")];
    let manifest = manifest_for("com.example.flags", "1.0.0", &files, "normal.txt");
    let manifest_raw = manifest.to_json().expect("manifest JSON");

    let encrypted = TestZip::new(vec![
        ZipEntrySpec::new("manifest.json", &manifest_raw, 0),
        ZipEntrySpec::new("normal.txt", b"ok", 0).flags(0x0801),
    ])
    .build();
    assert_eq!(
        verify_package(&encrypted, None, &unsigned_policy()),
        Err(ComponentError::EncryptedEntry)
    );

    let unsupported = TestZip::new(vec![
        ZipEntrySpec::new("manifest.json", &manifest_raw, 0),
        ZipEntrySpec::new("normal.txt", b"ok", 99),
    ])
    .build();
    assert_eq!(
        verify_package(&unsupported, None, &unsigned_policy()),
        Err(ComponentError::UnsupportedCompression)
    );

    let extra_flags = TestZip::new(vec![
        ZipEntrySpec::new("manifest.json", &manifest_raw, 0),
        ZipEntrySpec::new("normal.txt", b"ok", 0).flags(0x0820),
    ])
    .build();
    assert_eq!(
        verify_package(&extra_flags, None, &unsigned_policy()),
        Err(ComponentError::UnsupportedZipFlags)
    );

    let non_utf8 = TestZip::new(vec![
        ZipEntrySpec::new("manifest.json", &manifest_raw, 0),
        ZipEntrySpec::raw(b"caf\xe9.txt".to_vec(), b"x".to_vec(), 0).flags(0),
    ])
    .build();
    assert_eq!(
        verify_package(&non_utf8, None, &unsigned_policy()),
        Err(ComponentError::InvalidFilenameEncoding)
    );
}

#[test]
fn utf8_name_and_empty_deflate_stream_are_accepted() {
    let files: [(&str, &[u8]); 2] = [("café.txt", b"coffee"), ("empty.bin", b"")];
    let manifest = manifest_for("com.example.utf8", "1.0.0", &files, "café.txt");
    let archive = package(&manifest, &files, 8, true);
    let report = verify_package(&archive, None, &unsigned_policy()).expect("UTF-8 package");
    assert_eq!(report.file_count, 2);
    assert_eq!(report.total_uncompressed_bytes, 6);
}

#[test]
fn compression_bomb_ratio_is_rejected_before_emitting_payload() {
    let zeros = vec![0_u8; 1024 * 1024];
    let files: [(&str, &[u8]); 1] = [("zeros.bin", zeros.as_slice())];
    let manifest = manifest_for("com.example.bomb", "1.0.0", &files, "zeros.bin");
    let archive = package(&manifest, &files, 8, false);
    assert!(
        archive.len() < 10_000,
        "test archive should be highly compressed"
    );
    assert_eq!(
        verify_package(&archive, None, &unsigned_policy()),
        Err(ComponentError::CompressionRatioExceeded)
    );
}

#[test]
fn undeclared_and_missing_entries_are_rejected() {
    let files: [(&str, &[u8]); 1] = [("declared.bin", b"declared")];
    let manifest = manifest_for("com.example.membership", "1.0.0", &files, "declared.bin");
    let manifest_raw = manifest.to_json().expect("manifest JSON");

    let extra = TestZip::new(vec![
        ZipEntrySpec::new("manifest.json", &manifest_raw, 0),
        ZipEntrySpec::new("declared.bin", b"declared", 0),
        ZipEntrySpec::new("extra.bin", b"extra", 0),
    ])
    .build();
    assert_eq!(
        verify_package(&extra, None, &unsigned_policy()),
        Err(ComponentError::UnexpectedArchiveEntry)
    );

    let missing = TestZip::new(vec![ZipEntrySpec::new("manifest.json", &manifest_raw, 0)]).build();
    assert_eq!(
        verify_package(&missing, None, &unsigned_policy()),
        Err(ComponentError::MissingPayloadFile)
    );

    let no_manifest = TestZip::new(vec![ZipEntrySpec::new("declared.bin", b"declared", 0)]).build();
    assert_eq!(
        verify_package(&no_manifest, None, &unsigned_policy()),
        Err(ComponentError::MissingManifest)
    );
}

#[test]
fn truncated_trailing_garbage_and_multi_disk_or_zip64_markers_are_rejected() {
    let files: [(&str, &[u8]); 1] = [("a.bin", b"data")];
    let manifest = manifest_for("com.example.archive", "1.0.0", &files, "a.bin");
    let archive = package(&manifest, &files, 0, false);

    assert_eq!(
        verify_package(&archive[..10], None, &unsigned_policy()),
        Err(ComponentError::ZipTruncated)
    );
    let mut trailing = archive.clone();
    trailing.extend_from_slice(b"garbage");
    assert_eq!(
        verify_package(&trailing, None, &unsigned_policy()),
        Err(ComponentError::InvalidZip)
    );

    let eocd = archive.len() - 22;
    let mut zip64 = archive.clone();
    zip64[eocd + 8..eocd + 10].copy_from_slice(&u16::MAX.to_le_bytes());
    zip64[eocd + 10..eocd + 12].copy_from_slice(&u16::MAX.to_le_bytes());
    assert_eq!(
        verify_package(&zip64, None, &unsigned_policy()),
        Err(ComponentError::Zip64Unsupported)
    );

    let mut multi_disk = archive;
    multi_disk[eocd + 4..eocd + 6].copy_from_slice(&1_u16.to_le_bytes());
    multi_disk[eocd + 6..eocd + 8].copy_from_slice(&1_u16.to_le_bytes());
    assert_eq!(
        verify_package(&multi_disk, None, &unsigned_policy()),
        Err(ComponentError::MultiDiskUnsupported)
    );
}

#[test]
fn package_limits_cover_input_entries_and_central_directory() {
    let files: [(&str, &[u8]); 1] = [("a.bin", b"data")];
    let manifest = manifest_for("com.example.limits", "1.0.0", &files, "a.bin");
    let archive = package(&manifest, &files, 0, false);

    let limits = ComponentLimits {
        max_package_bytes: archive.len() - 1,
        ..ComponentLimits::default()
    };
    let policy = VerificationPolicy {
        limits,
        signature_policy: SignaturePolicy::Optional,
        now_unix_seconds: 100,
    };
    assert_eq!(
        verify_package(&archive, None, &policy),
        Err(ComponentError::PackageTooLarge)
    );

    let limits = ComponentLimits {
        max_entries: 1,
        ..ComponentLimits::default()
    };
    let policy = VerificationPolicy {
        limits,
        signature_policy: SignaturePolicy::Optional,
        now_unix_seconds: 100,
    };
    assert_eq!(
        verify_package(&archive, None, &policy),
        Err(ComponentError::TooManyEntries)
    );

    let limits = ComponentLimits {
        max_central_directory_bytes: 10,
        ..ComponentLimits::default()
    };
    let policy = VerificationPolicy {
        limits,
        signature_policy: SignaturePolicy::Optional,
        now_unix_seconds: 100,
    };
    assert_eq!(
        verify_package(&archive, None, &policy),
        Err(ComponentError::CentralDirectoryTooLarge)
    );
}

#[test]
fn package_reports_manifest_size_limit_and_bad_manifest_json() {
    let files: [(&str, &[u8]); 1] = [("a.bin", b"data")];
    let manifest = manifest_for("com.example.manifestlimit", "1.0.0", &files, "a.bin");
    let archive = package(&manifest, &files, 0, false);
    let limits = ComponentLimits {
        max_manifest_bytes: 10,
        ..ComponentLimits::default()
    };
    let policy = VerificationPolicy {
        limits,
        signature_policy: SignaturePolicy::Optional,
        now_unix_seconds: 100,
    };
    assert_eq!(
        verify_package(&archive, None, &policy),
        Err(ComponentError::ManifestTooLarge)
    );

    let malformed_manifest =
        TestZip::new(vec![ZipEntrySpec::new("manifest.json", b"{not-json", 0)]).build();
    assert_eq!(
        verify_package(&malformed_manifest, None, &unsigned_policy()),
        Err(ComponentError::InvalidManifestJson)
    );
}

#[test]
fn signed_package_with_unknown_key_is_rejected() {
    let signer = test_signer(24, "release-unknown");
    let files: [(&str, &[u8]); 1] = [("a.bin", b"data")];
    let manifest = manifest_for("com.example.unknown", "1.0.0", &files, "a.bin");
    let archive = signed_package(&manifest, &files, &signer, 10, 20, 0, false);
    assert_eq!(
        verify_package(
            &archive,
            Some(&TrustStore::new()),
            &VerificationPolicy::required(15)
        ),
        Err(ComponentError::UnknownKey)
    );
}
