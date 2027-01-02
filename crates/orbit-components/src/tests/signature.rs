use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;

use crate::error::ComponentError;
use crate::limits::ComponentLimits;
use crate::signature::{
    SignatureEncoding, SignatureEnvelope, TrustStore, verify_manifest_signature,
};
use crate::tests::support::{signature_json, test_signer, trust_with};

#[test]
fn signed_manifest_verifies_in_base64_and_hex_with_domain_separation() {
    let signer = test_signer(7, "release-2027");
    let trust = trust_with(&signer);
    let manifest_raw = br#"{"schema_version":1,"id":"com.example.demo"}"#;

    for encoding in [SignatureEncoding::Base64, SignatureEncoding::Hex] {
        let envelope_raw = signature_json(&signer, manifest_raw, 1_000, 2_000, encoding);
        let envelope = SignatureEnvelope::from_json(&envelope_raw).expect("parse envelope");
        let verified =
            verify_manifest_signature(&envelope, manifest_raw, &trust, 1_000).expect("valid");
        assert_eq!(verified.key_id, signer.key_id);
        assert_eq!(verified.issued_at, 1_000);
        assert_eq!(verified.expires_at, 2_000);
        assert_eq!(envelope.key_id(), signer.key_id);

        let roundtrip = envelope.to_json().expect("serialize envelope");
        assert_eq!(
            SignatureEnvelope::from_json(&roundtrip).expect("reparse envelope"),
            envelope
        );
    }

    let envelope = SignatureEnvelope::from_json(&signature_json(
        &signer,
        manifest_raw,
        1_000,
        2_000,
        SignatureEncoding::Base64,
    ))
    .expect("envelope");
    assert!(
        verify_manifest_signature(&envelope, manifest_raw, &trust, 1_999).is_ok(),
        "expiry boundary is exclusive"
    );
    assert_eq!(
        verify_manifest_signature(&envelope, b"tampered", &trust, 1_500),
        Err(ComponentError::InvalidSignature)
    );
}

#[test]
fn signature_rejects_wrong_unknown_and_untrusted_keys() {
    let signer = test_signer(1, "release-a");
    let other = test_signer(2, "release-b");
    let raw = b"manifest bytes";
    let envelope = SignatureEnvelope::from_json(&signature_json(
        &signer,
        raw,
        10,
        20,
        SignatureEncoding::Base64,
    ))
    .expect("envelope");

    assert_eq!(
        verify_manifest_signature(&envelope, raw, &TrustStore::new(), 15),
        Err(ComponentError::UnknownKey)
    );
    assert_eq!(
        verify_manifest_signature(&envelope, raw, &trust_with(&other), 15),
        Err(ComponentError::UnknownKey)
    );

    let mut wrong_key = trust_with(&signer);
    wrong_key
        .add_key(
            "release-b",
            &other.public_key(),
            None,
            &ComponentLimits::default(),
        )
        .expect("add other key");
    let mut value: serde_json::Value = serde_json::from_slice(&signature_json(
        &signer,
        raw,
        10,
        20,
        SignatureEncoding::Base64,
    ))
    .expect("JSON value");
    value["key_id"] = serde_json::json!("release-b");
    let mislabeled = SignatureEnvelope::from_json(&serde_json::to_vec(&value).expect("encode"))
        .expect("envelope");
    assert_eq!(
        verify_manifest_signature(&mislabeled, raw, &wrong_key, 15),
        Err(ComponentError::InvalidSignature)
    );
}

#[test]
fn signature_enforces_validity_window_and_both_revocation_paths() {
    let signer = test_signer(3, "release-time");
    let raw = b"time checked manifest";
    let envelope = SignatureEnvelope::from_json(&signature_json(
        &signer,
        raw,
        100,
        200,
        SignatureEncoding::Base64,
    ))
    .expect("envelope");
    let trust = trust_with(&signer);

    assert_eq!(
        verify_manifest_signature(&envelope, raw, &trust, 99),
        Err(ComponentError::SignatureNotYetValid)
    );
    assert_eq!(
        verify_manifest_signature(&envelope, raw, &trust, 200),
        Err(ComponentError::SignatureExpired)
    );

    let mut value: serde_json::Value = serde_json::from_slice(&signature_json(
        &signer,
        raw,
        100,
        200,
        SignatureEncoding::Base64,
    ))
    .expect("JSON");
    value["revocation_reason"] = serde_json::json!("superseded");
    let revoked_envelope =
        SignatureEnvelope::from_json(&serde_json::to_vec(&value).expect("encode"))
            .expect("envelope");
    assert_eq!(
        verify_manifest_signature(&revoked_envelope, raw, &trust, 150),
        Err(ComponentError::SignatureRevoked)
    );

    let mut revoked_trust = trust.clone();
    revoked_trust
        .revoke(
            &signer.key_id,
            120,
            Some("compromised"),
            &ComponentLimits::default(),
        )
        .expect("revoke key");
    assert_eq!(
        verify_manifest_signature(&envelope, raw, &revoked_trust, 150),
        Err(ComponentError::KeyRevoked)
    );
}

#[test]
fn envelope_rejects_bad_base64_hex_lengths_windows_and_unknown_fields() {
    let signer = test_signer(4, "release-invalid");
    let raw = b"manifest";
    let baseline = || {
        let value: serde_json::Value = serde_json::from_slice(&signature_json(
            &signer,
            raw,
            10,
            20,
            SignatureEncoding::Base64,
        ))
        .expect("JSON");
        value
    };

    let mut value = baseline();
    value["signature"] = serde_json::json!("***");
    assert_eq!(
        SignatureEnvelope::from_json(&serde_json::to_vec(&value).expect("encode")),
        Err(ComponentError::InvalidBase64)
    );

    let mut value = baseline();
    value["signature_encoding"] = serde_json::json!("hex");
    value["signature"] = serde_json::json!("not-hex");
    assert_eq!(
        SignatureEnvelope::from_json(&serde_json::to_vec(&value).expect("encode")),
        Err(ComponentError::InvalidHex)
    );

    for (encoding, signature) in [
        ("base64", ""),
        ("hex", ""),
        ("base64", "AA=="),
        ("hex", "00ff"),
    ] {
        let mut value = baseline();
        value["signature_encoding"] = serde_json::json!(encoding);
        value["signature"] = serde_json::json!(signature);
        assert_eq!(
            SignatureEnvelope::from_json(&serde_json::to_vec(&value).expect("encode")),
            Err(ComponentError::InvalidSignatureLength)
        );
    }

    let mut value = baseline();
    value["expires_at"] = serde_json::json!(10);
    assert_eq!(
        SignatureEnvelope::from_json(&serde_json::to_vec(&value).expect("encode")),
        Err(ComponentError::InvalidValidityWindow)
    );

    let mut value = baseline();
    value["unexpected"] = serde_json::json!(true);
    assert_eq!(
        SignatureEnvelope::from_json(&serde_json::to_vec(&value).expect("encode")),
        Err(ComponentError::InvalidSignatureJson)
    );

    let mut value = baseline();
    value["schema_version"] = serde_json::json!(2);
    assert_eq!(
        SignatureEnvelope::from_json(&serde_json::to_vec(&value).expect("encode")),
        Err(ComponentError::UnsupportedSignatureSchema)
    );

    let mut value = baseline();
    value["algorithm"] = serde_json::json!("rsa");
    assert_eq!(
        SignatureEnvelope::from_json(&serde_json::to_vec(&value).expect("encode")),
        Err(ComponentError::InvalidSignatureJson)
    );
}

#[test]
fn trust_import_export_supports_hex_and_base64_and_never_emits_private_material() {
    let signer = test_signer(8, "release-export");
    let public_hex = hex::encode(signer.public_key());
    let public_base64 = BASE64_STANDARD.encode(signer.public_key());
    let document = serde_json::json!({
        "schema_version": 1,
        "keys": [
            {
                "key_id": "hex-key",
                "public_key": public_hex,
                "public_key_encoding": "hex",
                "note": "offline key"
            },
            {
                "key_id": "base64-key",
                "public_key": public_base64,
                "public_key_encoding": "base64"
            }
        ],
        "revocations": [
            {"key_id": "old-key", "revoked_at": 1234, "reason": "retired"}
        ]
    });
    let trust = TrustStore::from_json(&serde_json::to_vec(&document).expect("encode trust"))
        .expect("import trust");
    assert_eq!(
        trust.key_ids().collect::<Vec<_>>(),
        vec!["base64-key", "hex-key"]
    );
    assert_eq!(trust.revoked_key_ids().collect::<Vec<_>>(), vec!["old-key"]);
    assert!(trust.is_revoked("old-key"));

    let exported = trust.export_json_pretty().expect("export trust");
    assert!(exported.contains("hex-key"));
    assert!(!exported.to_ascii_lowercase().contains("private"));
    assert!(!exported.contains("secret"));
    let reimported = TrustStore::from_json(exported.as_bytes()).expect("reimport");
    assert_eq!(
        reimported.export_json().expect("export"),
        trust.export_json().expect("export")
    );

    let keys = trust.export_keys_json().expect("export keys");
    let revocations = trust.export_revocations_json().expect("export revocations");
    let mut roundtrip = TrustStore::new();
    roundtrip.import_keys_json(&keys).expect("import keys");
    roundtrip
        .import_revocations_json(&revocations)
        .expect("import revocations");
    assert_eq!(
        roundtrip.export_json().expect("export"),
        trust.export_json().expect("export")
    );
}

#[test]
fn trust_rejects_duplicate_keys_revocations_bad_lengths_and_bad_encodings() {
    let signer = test_signer(9, "release-validation");
    let public_hex = hex::encode(signer.public_key());
    let duplicate = serde_json::json!({
        "schema_version": 1,
        "keys": [
            {"key_id": "same", "public_key": public_hex, "public_key_encoding": "hex"},
            {"key_id": "same", "public_key": public_hex, "public_key_encoding": "hex"}
        ],
        "revocations": []
    });
    assert_eq!(
        TrustStore::from_json(&serde_json::to_vec(&duplicate).expect("encode")),
        Err(ComponentError::DuplicateKey)
    );

    let duplicate_revocations = serde_json::json!({
        "schema_version": 1,
        "keys": [],
        "revocations": [
            {"key_id": "same", "revoked_at": 1},
            {"key_id": "same", "revoked_at": 2}
        ]
    });
    assert_eq!(
        TrustStore::from_json(&serde_json::to_vec(&duplicate_revocations).expect("encode")),
        Err(ComponentError::DuplicateRevocation)
    );

    let cases = [
        (
            serde_json::json!({"key_id": "k", "public_key": "", "public_key_encoding": "hex"}),
            ComponentError::InvalidPublicKeyLength,
        ),
        (
            serde_json::json!({"key_id": "k", "public_key": "00ff", "public_key_encoding": "hex"}),
            ComponentError::InvalidPublicKeyLength,
        ),
        (
            serde_json::json!({"key_id": "k", "public_key": "zz", "public_key_encoding": "hex"}),
            ComponentError::InvalidHex,
        ),
        (
            serde_json::json!({"key_id": "k", "public_key": "***", "public_key_encoding": "base64"}),
            ComponentError::InvalidBase64,
        ),
        (
            serde_json::json!({"key_id": "../bad", "public_key": public_hex, "public_key_encoding": "hex"}),
            ComponentError::InvalidKeyId,
        ),
    ];
    for (key, expected) in cases {
        let document = serde_json::json!({
            "schema_version": 1,
            "keys": [key],
            "revocations": []
        });
        assert_eq!(
            TrustStore::from_json(&serde_json::to_vec(&document).expect("encode")),
            Err(expected)
        );
    }

    let invalid_curve_key = (0_u8..=u8::MAX)
        .find_map(|last| {
            let mut candidate = [0_u8; 32];
            candidate[31] = last;
            ed25519_dalek::VerifyingKey::from_bytes(&candidate)
                .is_err()
                .then_some(candidate)
        })
        .expect("some 32-byte encodings are not curve points");
    let document = serde_json::json!({
        "schema_version": 1,
        "keys": [{
            "key_id": "invalid-point",
            "public_key": hex::encode(invalid_curve_key),
            "public_key_encoding": "hex"
        }],
        "revocations": []
    });
    assert_eq!(
        TrustStore::from_json(&serde_json::to_vec(&document).expect("encode")),
        Err(ComponentError::InvalidPublicKey)
    );
}

#[test]
fn trust_rejects_unknown_schema_version_private_key_fields_and_import_conflicts() {
    let signer = test_signer(10, "release-conflict");
    let public_hex = hex::encode(signer.public_key());
    let private_field = serde_json::json!({
        "schema_version": 1,
        "keys": [{
            "key_id": "k",
            "public_key": public_hex,
            "public_key_encoding": "hex",
            "private_key": "do-not-accept"
        }],
        "revocations": []
    });
    assert_eq!(
        TrustStore::from_json(&serde_json::to_vec(&private_field).expect("encode")),
        Err(ComponentError::InvalidTrustJson)
    );
    let wrong_schema = serde_json::json!({
        "schema_version": 9,
        "keys": [],
        "revocations": []
    });
    assert_eq!(
        TrustStore::from_json(&serde_json::to_vec(&wrong_schema).expect("encode")),
        Err(ComponentError::UnsupportedTrustSchema)
    );

    let mut trust = TrustStore::new();
    trust
        .add_key("k", &signer.public_key(), None, &ComponentLimits::default())
        .expect("add key");
    let conflict = serde_json::json!({
        "schema_version": 1,
        "keys": [{
            "key_id": "k",
            "public_key": public_hex,
            "public_key_encoding": "hex"
        }],
        "revocations": []
    });
    assert_eq!(
        trust.import_json(&serde_json::to_vec(&conflict).expect("encode")),
        Err(ComponentError::DuplicateKey)
    );
}

#[test]
fn debug_output_redacts_signatures_keys_and_notes() {
    let signer = test_signer(11, "release-debug");
    let raw = b"debug manifest";
    let envelope_raw = signature_json(&signer, raw, 1, 2, SignatureEncoding::Base64);
    let envelope = SignatureEnvelope::from_json(&envelope_raw).expect("envelope");
    let envelope_debug = format!("{envelope:?}");
    let encoded_signature = BASE64_STANDARD.encode(signer.signature(raw));
    assert!(envelope_debug.contains("release-debug"));
    assert!(!envelope_debug.contains(&encoded_signature));
    assert!(envelope_debug.contains("REDACTED"));

    let mut trust = TrustStore::new();
    trust
        .add_key(
            &signer.key_id,
            &signer.public_key(),
            Some("sensitive note"),
            &ComponentLimits::default(),
        )
        .expect("add key");
    let trust_debug = format!("{trust:?}");
    assert!(trust_debug.contains("release-debug"));
    assert!(!trust_debug.contains(&hex::encode(signer.public_key())));
    assert!(!trust_debug.contains("sensitive note"));
}
