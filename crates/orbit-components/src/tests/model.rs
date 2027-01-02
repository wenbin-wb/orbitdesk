use std::cmp::Ordering;

use crate::error::ComponentError;
use crate::limits::ComponentLimits;
use crate::manifest::{
    MANIFEST_SCHEMA_VERSION, Manifest, ManifestFile, is_reserved_package_path, is_sha256_hex,
};
use crate::path::{PathViolation, validate_component_id, validate_relative_path};
use crate::tests::support::{manifest_for, sha256_hex};
use crate::version::Version;

#[test]
fn semver_orders_core_prerelease_and_ignores_build_metadata() {
    let ordered = [
        "1.0.0-alpha",
        "1.0.0-alpha.1",
        "1.0.0-alpha.beta",
        "1.0.0-beta",
        "1.0.0-beta.2",
        "1.0.0-beta.11",
        "1.0.0-rc.1",
        "1.0.0",
        "1.0.1",
        "1.1.0",
        "2.0.0",
    ]
    .map(|text| Version::parse(text).expect("valid semver"));
    for pair in ordered.windows(2) {
        assert_eq!(pair[0].cmp(&pair[1]), Ordering::Less);
    }

    let build_one = Version::parse("1.2.3+linux.x86").expect("build metadata");
    let build_two = Version::parse("1.2.3+mac").expect("build metadata");
    assert_eq!(build_one, build_two);
    assert_eq!(build_one.cmp(&build_two), Ordering::Equal);
    assert_ne!(build_one.to_string(), build_two.to_string());
    assert!(build_one.has_build_metadata());
    assert!(!build_one.has_prerelease());
}

#[test]
fn semver_strictly_rejects_noncanonical_inputs() {
    let too_long = format!("1.0.0+{}", "a".repeat(80));
    let invalid = [
        "",
        "v1.0.0",
        " 1.0.0",
        "1.0.0 ",
        "1.0.0\n",
        "1",
        "1.0",
        "1.0.0.0",
        "01.0.0",
        "1.00.0",
        "1.0.0-",
        "1.0.0-01",
        "1.0.0-alpha..1",
        "1.0.0+",
        "1.0.0+a..b",
        "1.0.0+build+again",
        "1.0.0-é",
        "1.0.0+x_y",
        too_long.as_str(),
    ];
    for text in invalid {
        assert!(
            Version::parse(text).is_err(),
            "accepted invalid version {text:?}"
        );
    }

    let valid = Version::parse("1.0.0-0A.beta-1+001.sha.abc").expect("valid prerelease/build");
    assert_eq!(valid.to_string(), "1.0.0-0A.beta-1+001.sha.abc");
    assert_eq!(
        serde_json::from_str::<Version>("\"2.3.4\"").expect("version JSON"),
        Version::parse("2.3.4").expect("version")
    );
    assert!(serde_json::from_str::<Version>("2").is_err());
    assert!(serde_json::from_str::<Version>("\" 2.3.4\"").is_err());
}

#[test]
fn manifest_json_roundtrips_and_rejects_unknown_fields_and_schema() {
    let manifest = manifest_for(
        "com.example.notes",
        "1.2.3-beta.1+sha.abc",
        &[("bin/notes", b"payload"), ("assets/readme.txt", b"hello")],
        "bin/notes",
    );
    let json = manifest.to_json_pretty().expect("serialize manifest");
    let parsed = Manifest::from_json(json.as_bytes()).expect("parse manifest");
    assert_eq!(parsed, manifest);
    assert_eq!(
        Manifest::from_json(&manifest.to_json().expect("serialize"))
            .expect("parse")
            .to_json()
            .expect("serialize"),
        manifest.to_json().expect("serialize")
    );

    let mut value = serde_json::to_value(&manifest).expect("JSON value");
    value["unknown_field"] = serde_json::json!(true);
    assert_eq!(
        Manifest::from_json(&serde_json::to_vec(&value).expect("encode")),
        Err(ComponentError::InvalidManifestJson)
    );

    value
        .as_object_mut()
        .expect("object")
        .remove("unknown_field");
    value["schema_version"] = serde_json::json!(MANIFEST_SCHEMA_VERSION + 1);
    assert_eq!(
        Manifest::from_json(&serde_json::to_vec(&value).expect("encode")),
        Err(ComponentError::UnsupportedManifestSchema)
    );

    let duplicate_name = String::from_utf8(manifest.to_json().expect("manifest"))
        .expect("UTF-8 JSON")
        .replace(
            "\"name\":\"Offline Component\"",
            "\"name\":\"One\",\"name\":\"Two\"",
        );
    assert_eq!(
        Manifest::from_json(duplicate_name.as_bytes()),
        Err(ComponentError::InvalidManifestJson)
    );

    let overlong_version = String::from_utf8(manifest.to_json().expect("manifest"))
        .expect("UTF-8 JSON")
        .replace(
            "\"version\":\"1.2.3-beta.1+sha.abc\"",
            &format!("\"version\":\"1.0.0+{}\"", "a".repeat(80)),
        );
    assert_eq!(
        Manifest::from_json(overlong_version.as_bytes()),
        Err(ComponentError::InvalidManifestJson)
    );
}

#[test]
fn manifest_rejects_every_unsafe_relative_path_shape() {
    let cases = [
        ("/etc/passwd", PathViolation::Absolute),
        ("../escape", PathViolation::ParentTraversal),
        ("a/../b", PathViolation::ParentTraversal),
        ("a\\b", PathViolation::Backslash),
        ("C:/Windows/x", PathViolation::DriveOrColon),
        ("//server/share", PathViolation::Absolute),
        ("a//b", PathViolation::EmptySegment),
        ("./a", PathViolation::CurrentDirectory),
        ("a/", PathViolation::EmptySegment),
        ("a\0b", PathViolation::ControlCharacter),
        ("a\nb", PathViolation::ControlCharacter),
        ("a./b", PathViolation::WindowsReservedName),
        ("dir/CON.txt", PathViolation::WindowsReservedName),
        ("dir/lpt9", PathViolation::WindowsReservedName),
    ];
    for (path, expected) in cases {
        assert_eq!(
            validate_relative_path(path, 240),
            Err(expected),
            "unexpected result for {path:?}"
        );
    }
    assert_eq!(
        validate_relative_path(&"a".repeat(241), 240),
        Err(PathViolation::TooLong)
    );
    assert_eq!(validate_relative_path("", 240), Err(PathViolation::Empty));
    assert!(validate_relative_path("assets/café.txt", 240).is_ok());
}

#[test]
fn manifest_rejects_duplicate_reserved_and_undeclared_entry_paths() {
    let mut manifest = manifest_for("com.example.dup", "1.0.0", &[("a.txt", b"a")], "a.txt");
    manifest.files.push(ManifestFile {
        path: "A.txt".to_owned(),
        size: 1,
        sha256: sha256_hex(b"a"),
    });
    assert_eq!(
        manifest.validate(),
        Err(ComponentError::DuplicateManifestPath)
    );

    for reserved in ["manifest.json", "signature.json", "MANIFEST.JSON/data"] {
        let mut manifest = manifest_for(
            "com.example.reserved",
            "1.0.0",
            &[("ok.bin", b"a")],
            "ok.bin",
        );
        manifest.files.push(ManifestFile {
            path: reserved.to_owned(),
            size: 1,
            sha256: sha256_hex(b"a"),
        });
        assert_eq!(
            manifest.validate(),
            Err(ComponentError::ReservedManifestPath)
        );
    }
    assert!(is_reserved_package_path("Signature.json/nested"));

    let mut manifest = manifest_for("com.example.entry", "1.0.0", &[("a.txt", b"a")], "a.txt");
    manifest.entry = "missing.txt".to_owned();
    assert_eq!(manifest.validate(), Err(ComponentError::InvalidEntry));
    manifest.entry = "../a.txt".to_owned();
    assert_eq!(manifest.validate(), Err(ComponentError::InvalidEntry));
}

#[test]
fn manifest_enforces_counts_sizes_hashes_and_text_limits() {
    let limits = ComponentLimits {
        max_manifest_files: 1,
        ..ComponentLimits::default()
    };
    let manifest = manifest_for(
        "com.example.limits",
        "1.0.0",
        &[("a", b"a"), ("b", b"b")],
        "a",
    );
    assert_eq!(
        manifest.validate_with_limits(&limits),
        Err(ComponentError::TooManyFiles)
    );

    let limits = ComponentLimits {
        max_single_file_bytes: 3,
        ..ComponentLimits::default()
    };
    let manifest = manifest_for("com.example.size", "1.0.0", &[("a", b"1234")], "a");
    assert_eq!(
        manifest.validate_with_limits(&limits),
        Err(ComponentError::SingleFileTooLarge)
    );

    let limits = ComponentLimits {
        max_total_uncompressed_bytes: 3,
        ..ComponentLimits::default()
    };
    let manifest = manifest_for(
        "com.example.total",
        "1.0.0",
        &[("a", b"12"), ("b", b"34")],
        "a",
    );
    assert_eq!(
        manifest.validate_with_limits(&limits),
        Err(ComponentError::TotalSizeTooLarge)
    );

    let mut manifest = manifest_for("com.example.hash", "1.0.0", &[("a", b"a")], "a");
    manifest.files[0].sha256 = "ABCD".to_owned();
    assert_eq!(manifest.validate(), Err(ComponentError::InvalidFileHash));
    assert!(!is_sha256_hex(&"A".repeat(64)));
    assert!(is_sha256_hex(&sha256_hex(b"a")));

    let limits = ComponentLimits {
        max_version_bytes: 4,
        ..ComponentLimits::default()
    };
    let manifest = manifest_for("com.example.version", "1.0.0", &[("a", b"a")], "a");
    assert_eq!(
        manifest.validate_with_limits(&limits),
        Err(ComponentError::VersionTooLong)
    );

    let mut manifest = manifest_for("com.example.name", "1.0.0", &[("a", b"a")], "a");
    manifest.name = "  ".to_owned();
    assert_eq!(
        manifest.validate(),
        Err(ComponentError::InvalidComponentName)
    );
    manifest.name = "ok".to_owned();
    manifest.description = "x".repeat(5000);
    assert_eq!(manifest.validate(), Err(ComponentError::InvalidDescription));

    assert!(validate_component_id("com.example.app_1-beta", 128).is_ok());
    assert_eq!(
        validate_component_id("../escape", 128),
        Err(ComponentError::InvalidComponentId)
    );
    assert_eq!(
        validate_component_id("CON", 128),
        Err(ComponentError::InvalidComponentId)
    );
}
