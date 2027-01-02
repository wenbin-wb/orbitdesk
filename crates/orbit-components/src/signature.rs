use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use ed25519_dalek::{Signature, VerifyingKey};
use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};

use crate::error::ComponentError;
use crate::limits::ComponentLimits;
use crate::path::validate_key_id;

pub const TRUST_SCHEMA_VERSION: u32 = 1;
pub const SIGNATURE_SCHEMA_VERSION: u32 = 1;
pub const PUBLIC_KEY_LENGTH: usize = 32;
pub const SIGNATURE_LENGTH: usize = 64;
pub const SIGNING_DOMAIN: &[u8] = b"orbitdesk.component.manifest.v1\0";

const UNSUPPORTED_TRUST_SCHEMA: &str = "unsupported trust store schema version";
const UNSUPPORTED_SIGNATURE_SCHEMA: &str = "unsupported signature envelope schema version";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyEncoding {
    #[default]
    Hex,
    Base64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SignatureEncoding {
    #[default]
    Base64,
    Hex,
}

#[derive(Clone, PartialEq, Eq)]
pub struct SignatureEnvelope {
    key_id: String,
    signature: [u8; SIGNATURE_LENGTH],
    signature_encoding: SignatureEncoding,
    issued_at: u64,
    expires_at: u64,
    revocation_reason: Option<String>,
}

impl fmt::Debug for SignatureEnvelope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SignatureEnvelope")
            .field("key_id", &self.key_id)
            .field("signature", &"[REDACTED]")
            .field("issued_at", &self.issued_at)
            .field("expires_at", &self.expires_at)
            .field("revoked", &self.revocation_reason.is_some())
            .finish()
    }
}

impl SignatureEnvelope {
    pub fn from_json(bytes: &[u8]) -> Result<Self, ComponentError> {
        Self::from_json_with_limits(bytes, &ComponentLimits::default())
    }

    pub fn from_json_with_limits(
        bytes: &[u8],
        limits: &ComponentLimits,
    ) -> Result<Self, ComponentError> {
        if bytes.len() > limits.max_signature_bytes {
            return Err(ComponentError::InvalidSignatureJson);
        }
        let wire: SignatureWire = serde_json::from_slice(bytes).map_err(|error| {
            if error.to_string().contains(UNSUPPORTED_SIGNATURE_SCHEMA) {
                ComponentError::UnsupportedSignatureSchema
            } else {
                ComponentError::InvalidSignatureJson
            }
        })?;
        validate_key_id(&wire.key_id, limits.max_key_id_bytes)?;
        if wire.expires_at <= wire.issued_at {
            return Err(ComponentError::InvalidValidityWindow);
        }
        if let Some(reason) = &wire.revocation_reason
            && (reason.len() > limits.max_key_note_bytes || reason.contains('\0'))
        {
            return Err(ComponentError::InvalidSignatureJson);
        }

        let signature_bytes = decode_encoded(
            &wire.signature,
            wire.signature_encoding,
            ComponentError::InvalidSignatureLength,
        )?;
        let signature: [u8; SIGNATURE_LENGTH] = signature_bytes
            .try_into()
            .map_err(|_| ComponentError::InvalidSignatureLength)?;

        Ok(Self {
            key_id: wire.key_id,
            signature,
            signature_encoding: wire.signature_encoding,
            issued_at: wire.issued_at,
            expires_at: wire.expires_at,
            revocation_reason: wire.revocation_reason,
        })
    }

    pub fn to_json(&self) -> Result<Vec<u8>, ComponentError> {
        let signature = encode_bytes(&self.signature, self.signature_encoding);
        let wire = SignatureOutput {
            schema_version: SIGNATURE_SCHEMA_VERSION,
            algorithm: "ed25519",
            key_id: &self.key_id,
            signature: &signature,
            signature_encoding: self.signature_encoding,
            issued_at: self.issued_at,
            expires_at: self.expires_at,
            revocation_reason: self.revocation_reason.as_deref(),
        };
        serde_json::to_vec(&wire).map_err(|_| ComponentError::SerializationFailed)
    }

    pub fn to_json_pretty(&self) -> Result<String, ComponentError> {
        let signature = encode_bytes(&self.signature, self.signature_encoding);
        let wire = SignatureOutput {
            schema_version: SIGNATURE_SCHEMA_VERSION,
            algorithm: "ed25519",
            key_id: &self.key_id,
            signature: &signature,
            signature_encoding: self.signature_encoding,
            issued_at: self.issued_at,
            expires_at: self.expires_at,
            revocation_reason: self.revocation_reason.as_deref(),
        };
        serde_json::to_string_pretty(&wire).map_err(|_| ComponentError::SerializationFailed)
    }

    pub fn key_id(&self) -> &str {
        &self.key_id
    }

    pub const fn issued_at(&self) -> u64 {
        self.issued_at
    }

    pub const fn expires_at(&self) -> u64 {
        self.expires_at
    }

    pub fn revocation_reason(&self) -> Option<&str> {
        self.revocation_reason.as_deref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSignature {
    pub key_id: String,
    pub issued_at: u64,
    pub expires_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TrustedKeyEntry {
    verifying_key: VerifyingKey,
    note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RevocationEntry {
    revoked_at: u64,
    reason: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct TrustStore {
    keys: BTreeMap<String, TrustedKeyEntry>,
    revocations: BTreeMap<String, RevocationEntry>,
}

impl fmt::Debug for TrustStore {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TrustStore")
            .field("key_ids", &self.keys.keys().collect::<Vec<_>>())
            .field(
                "revoked_key_ids",
                &self.revocations.keys().collect::<Vec<_>>(),
            )
            .finish()
    }
}

impl Default for TrustStore {
    fn default() -> Self {
        Self::new()
    }
}

impl TrustStore {
    pub fn new() -> Self {
        Self {
            keys: BTreeMap::new(),
            revocations: BTreeMap::new(),
        }
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self, ComponentError> {
        Self::from_json_with_limits(bytes, &ComponentLimits::default())
    }

    pub fn from_json_with_limits(
        bytes: &[u8],
        limits: &ComponentLimits,
    ) -> Result<Self, ComponentError> {
        let mut store = Self::new();
        store.import_json_with_limits(bytes, limits)?;
        Ok(store)
    }

    pub fn import_json(&mut self, bytes: &[u8]) -> Result<(), ComponentError> {
        self.import_json_with_limits(bytes, &ComponentLimits::default())
    }

    pub fn import_json_with_limits(
        &mut self,
        bytes: &[u8],
        limits: &ComponentLimits,
    ) -> Result<(), ComponentError> {
        check_trust_size(bytes, limits)?;
        let wire: TrustBundleWire = serde_json::from_slice(bytes).map_err(|error| {
            if error.to_string().contains(UNSUPPORTED_TRUST_SCHEMA) {
                ComponentError::UnsupportedTrustSchema
            } else {
                ComponentError::InvalidTrustJson
            }
        })?;
        self.import_parts(wire.keys, wire.revocations, limits)
    }

    pub fn import_keys_json(&mut self, bytes: &[u8]) -> Result<(), ComponentError> {
        self.import_keys_json_with_limits(bytes, &ComponentLimits::default())
    }

    pub fn import_keys_json_with_limits(
        &mut self,
        bytes: &[u8],
        limits: &ComponentLimits,
    ) -> Result<(), ComponentError> {
        check_trust_size(bytes, limits)?;
        let wire: TrustKeysWire = serde_json::from_slice(bytes).map_err(|error| {
            if error.to_string().contains(UNSUPPORTED_TRUST_SCHEMA) {
                ComponentError::UnsupportedTrustSchema
            } else {
                ComponentError::InvalidTrustJson
            }
        })?;
        self.import_parts(wire.keys, Vec::new(), limits)
    }

    pub fn import_revocations_json(&mut self, bytes: &[u8]) -> Result<(), ComponentError> {
        self.import_revocations_json_with_limits(bytes, &ComponentLimits::default())
    }

    pub fn import_revocations_json_with_limits(
        &mut self,
        bytes: &[u8],
        limits: &ComponentLimits,
    ) -> Result<(), ComponentError> {
        check_trust_size(bytes, limits)?;
        let wire: RevocationsWire = serde_json::from_slice(bytes).map_err(|error| {
            if error.to_string().contains(UNSUPPORTED_TRUST_SCHEMA) {
                ComponentError::UnsupportedTrustSchema
            } else {
                ComponentError::InvalidTrustJson
            }
        })?;
        self.import_parts(Vec::new(), wire.revocations, limits)
    }

    pub fn add_key(
        &mut self,
        key_id: &str,
        public_key: &[u8],
        note: Option<&str>,
        limits: &ComponentLimits,
    ) -> Result<(), ComponentError> {
        if self.keys.contains_key(key_id) {
            return Err(ComponentError::DuplicateKey);
        }
        let entry = parse_key_entry(key_id, public_key, note, limits)?;
        self.keys.insert(key_id.to_owned(), entry);
        Ok(())
    }

    pub fn revoke(
        &mut self,
        key_id: &str,
        revoked_at: u64,
        reason: Option<&str>,
        limits: &ComponentLimits,
    ) -> Result<(), ComponentError> {
        if self.revocations.contains_key(key_id) {
            return Err(ComponentError::DuplicateRevocation);
        }
        validate_key_id(key_id, limits.max_key_id_bytes)?;
        validate_optional_note(reason, limits.max_key_note_bytes)?;
        self.revocations.insert(
            key_id.to_owned(),
            RevocationEntry {
                revoked_at,
                reason: reason.map(str::to_owned),
            },
        );
        Ok(())
    }

    pub fn is_revoked(&self, key_id: &str) -> bool {
        self.revocations.contains_key(key_id)
    }

    pub fn key_ids(&self) -> impl Iterator<Item = &str> {
        self.keys.keys().map(String::as_str)
    }

    pub fn revoked_key_ids(&self) -> impl Iterator<Item = &str> {
        self.revocations.keys().map(String::as_str)
    }

    pub fn export_json(&self) -> Result<Vec<u8>, ComponentError> {
        let wire = self.bundle_output();
        serde_json::to_vec(&wire).map_err(|_| ComponentError::SerializationFailed)
    }

    pub fn export_json_pretty(&self) -> Result<String, ComponentError> {
        let wire = self.bundle_output();
        serde_json::to_string_pretty(&wire).map_err(|_| ComponentError::SerializationFailed)
    }

    pub fn export_keys_json(&self) -> Result<Vec<u8>, ComponentError> {
        let wire = TrustKeysOutput {
            schema_version: TRUST_SCHEMA_VERSION,
            keys: self.keys_output(),
        };
        serde_json::to_vec(&wire).map_err(|_| ComponentError::SerializationFailed)
    }

    pub fn export_revocations_json(&self) -> Result<Vec<u8>, ComponentError> {
        let wire = RevocationsOutput {
            schema_version: TRUST_SCHEMA_VERSION,
            revocations: self.revocations_output(),
        };
        serde_json::to_vec(&wire).map_err(|_| ComponentError::SerializationFailed)
    }

    fn import_parts(
        &mut self,
        keys: Vec<KeyWire>,
        revocations: Vec<RevocationWire>,
        limits: &ComponentLimits,
    ) -> Result<(), ComponentError> {
        let mut parsed_keys = Vec::with_capacity(keys.len());
        let mut seen_keys = BTreeSet::new();
        for key in keys {
            let bytes = decode_encoded(
                &key.public_key,
                key.public_key_encoding,
                ComponentError::InvalidPublicKeyLength,
            )?;
            validate_key_id(&key.key_id, limits.max_key_id_bytes)?;
            if self.keys.contains_key(&key.key_id) || !seen_keys.insert(key.key_id.clone()) {
                return Err(ComponentError::DuplicateKey);
            }
            parsed_keys.push((
                key.key_id.clone(),
                parse_key_entry(&key.key_id, &bytes, key.note.as_deref(), limits)?,
            ));
        }

        let mut parsed_revocations = Vec::with_capacity(revocations.len());
        let mut seen_revocations = BTreeSet::new();
        for revocation in revocations {
            validate_key_id(&revocation.key_id, limits.max_key_id_bytes)?;
            validate_optional_note(revocation.reason.as_deref(), limits.max_key_note_bytes)?;
            if self.revocations.contains_key(&revocation.key_id)
                || !seen_revocations.insert(revocation.key_id.clone())
            {
                return Err(ComponentError::DuplicateRevocation);
            }
            parsed_revocations.push((
                revocation.key_id,
                RevocationEntry {
                    revoked_at: revocation.revoked_at,
                    reason: revocation.reason,
                },
            ));
        }

        self.keys.extend(parsed_keys);
        self.revocations.extend(parsed_revocations);
        Ok(())
    }

    fn bundle_output(&self) -> TrustBundleOutput<'_> {
        TrustBundleOutput {
            schema_version: TRUST_SCHEMA_VERSION,
            keys: self.keys_output(),
            revocations: self.revocations_output(),
        }
    }

    fn keys_output(&self) -> Vec<KeyOutput<'_>> {
        self.keys
            .iter()
            .map(|(key_id, entry)| {
                let public_key = encode_bytes(&entry.verifying_key.to_bytes(), KeyEncoding::Hex);
                KeyOutput {
                    key_id,
                    public_key,
                    public_key_encoding: KeyEncoding::Hex,
                    note: entry.note.as_deref(),
                }
            })
            .collect()
    }

    fn revocations_output(&self) -> Vec<RevocationOutput<'_>> {
        self.revocations
            .iter()
            .map(|(key_id, entry)| RevocationOutput {
                key_id,
                revoked_at: entry.revoked_at,
                reason: entry.reason.as_deref(),
            })
            .collect()
    }

    fn verifying_key(&self, key_id: &str) -> Option<&VerifyingKey> {
        self.keys.get(key_id).map(|entry| &entry.verifying_key)
    }
}

/// Returns the exact domain-separated byte sequence covered by a package
/// signature.
pub fn manifest_signing_message(manifest_raw: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(SIGNING_DOMAIN.len() + manifest_raw.len());
    message.extend_from_slice(SIGNING_DOMAIN);
    message.extend_from_slice(manifest_raw);
    message
}

/// Verifies an Ed25519 signature over `SIGNING_DOMAIN || manifest_raw`.
pub fn verify_manifest_signature(
    envelope: &SignatureEnvelope,
    manifest_raw: &[u8],
    trust: &TrustStore,
    now_unix_seconds: u64,
) -> Result<VerifiedSignature, ComponentError> {
    if envelope.revocation_reason.is_some() {
        return Err(ComponentError::SignatureRevoked);
    }
    let verifying_key = trust
        .verifying_key(&envelope.key_id)
        .ok_or(ComponentError::UnknownKey)?;
    if trust.is_revoked(&envelope.key_id) {
        return Err(ComponentError::KeyRevoked);
    }
    if now_unix_seconds < envelope.issued_at {
        return Err(ComponentError::SignatureNotYetValid);
    }
    if now_unix_seconds >= envelope.expires_at {
        return Err(ComponentError::SignatureExpired);
    }
    let signature = Signature::from_bytes(&envelope.signature);
    let message = manifest_signing_message(manifest_raw);
    verifying_key
        .verify_strict(&message, &signature)
        .map_err(|_| ComponentError::InvalidSignature)?;
    Ok(VerifiedSignature {
        key_id: envelope.key_id.clone(),
        issued_at: envelope.issued_at,
        expires_at: envelope.expires_at,
    })
}

fn parse_key_entry(
    key_id: &str,
    public_key: &[u8],
    note: Option<&str>,
    limits: &ComponentLimits,
) -> Result<TrustedKeyEntry, ComponentError> {
    validate_key_id(key_id, limits.max_key_id_bytes)?;
    validate_optional_note(note, limits.max_key_note_bytes)?;
    let key_bytes: [u8; PUBLIC_KEY_LENGTH] = public_key
        .try_into()
        .map_err(|_| ComponentError::InvalidPublicKeyLength)?;
    let verifying_key =
        VerifyingKey::from_bytes(&key_bytes).map_err(|_| ComponentError::InvalidPublicKey)?;
    Ok(TrustedKeyEntry {
        verifying_key,
        note: note.map(str::to_owned),
    })
}

fn validate_optional_note(note: Option<&str>, max_bytes: usize) -> Result<(), ComponentError> {
    note.map_or(Ok(()), |reason| validate_note(reason, max_bytes))
}

fn validate_note(note: &str, max_bytes: usize) -> Result<(), ComponentError> {
    if note.len() > max_bytes || note.contains('\0') {
        Err(ComponentError::InvalidTrustJson)
    } else {
        Ok(())
    }
}

fn check_trust_size(bytes: &[u8], limits: &ComponentLimits) -> Result<(), ComponentError> {
    if bytes.len() > limits.max_trust_bytes {
        Err(ComponentError::InvalidTrustJson)
    } else {
        Ok(())
    }
}

fn decode_encoded(
    encoded: &str,
    encoding: impl Into<EncodingChoice>,
    length_error: ComponentError,
) -> Result<Vec<u8>, ComponentError> {
    let encoding = encoding.into();
    if encoded.is_empty() {
        return Err(length_error);
    }
    if encoded.len() > 512 {
        return Err(length_error);
    }
    match encoding {
        EncodingChoice::Hex => hex::decode(encoded).map_err(|_| ComponentError::InvalidHex),
        EncodingChoice::Base64 => BASE64_STANDARD
            .decode(encoded.as_bytes())
            .map_err(|_| ComponentError::InvalidBase64),
    }
}

fn encode_bytes(bytes: &[u8], encoding: impl Into<EncodingChoice>) -> String {
    match encoding.into() {
        EncodingChoice::Hex => hex::encode(bytes),
        EncodingChoice::Base64 => BASE64_STANDARD.encode(bytes),
    }
}

#[derive(Clone, Copy)]
enum EncodingChoice {
    Hex,
    Base64,
}

impl From<KeyEncoding> for EncodingChoice {
    fn from(value: KeyEncoding) -> Self {
        match value {
            KeyEncoding::Hex => Self::Hex,
            KeyEncoding::Base64 => Self::Base64,
        }
    }
}

impl From<SignatureEncoding> for EncodingChoice {
    fn from(value: SignatureEncoding) -> Self {
        match value {
            SignatureEncoding::Hex => Self::Hex,
            SignatureEncoding::Base64 => Self::Base64,
        }
    }
}

struct TrustSchema;

impl<'de> Deserialize<'de> for TrustSchema {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let version = u32::deserialize(deserializer)?;
        if version != TRUST_SCHEMA_VERSION {
            return Err(de::Error::custom(UNSUPPORTED_TRUST_SCHEMA));
        }
        Ok(Self)
    }
}

struct SignatureSchema;

impl<'de> Deserialize<'de> for SignatureSchema {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let version = u32::deserialize(deserializer)?;
        if version != SIGNATURE_SCHEMA_VERSION {
            return Err(de::Error::custom(UNSUPPORTED_SIGNATURE_SCHEMA));
        }
        Ok(Self)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignatureWire {
    #[serde(rename = "schema_version")]
    _schema_version: SignatureSchema,
    #[serde(rename = "algorithm")]
    _algorithm: SignatureAlgorithm,
    key_id: String,
    signature: String,
    #[serde(default)]
    signature_encoding: SignatureEncoding,
    issued_at: u64,
    expires_at: u64,
    #[serde(default)]
    revocation_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum SignatureAlgorithm {
    Ed25519,
}

#[derive(Serialize)]
struct SignatureOutput<'a> {
    schema_version: u32,
    algorithm: &'static str,
    key_id: &'a str,
    signature: &'a str,
    signature_encoding: SignatureEncoding,
    issued_at: u64,
    expires_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    revocation_reason: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustBundleWire {
    #[serde(rename = "schema_version")]
    _schema_version: TrustSchema,
    keys: Vec<KeyWire>,
    revocations: Vec<RevocationWire>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustKeysWire {
    #[serde(rename = "schema_version")]
    _schema_version: TrustSchema,
    keys: Vec<KeyWire>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevocationsWire {
    #[serde(rename = "schema_version")]
    _schema_version: TrustSchema,
    revocations: Vec<RevocationWire>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeyWire {
    key_id: String,
    public_key: String,
    #[serde(default)]
    public_key_encoding: KeyEncoding,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevocationWire {
    key_id: String,
    revoked_at: u64,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Serialize)]
struct TrustBundleOutput<'a> {
    schema_version: u32,
    keys: Vec<KeyOutput<'a>>,
    revocations: Vec<RevocationOutput<'a>>,
}

#[derive(Serialize)]
struct TrustKeysOutput<'a> {
    schema_version: u32,
    keys: Vec<KeyOutput<'a>>,
}

#[derive(Serialize)]
struct RevocationsOutput<'a> {
    schema_version: u32,
    revocations: Vec<RevocationOutput<'a>>,
}

#[derive(Serialize)]
struct KeyOutput<'a> {
    key_id: &'a str,
    public_key: String,
    public_key_encoding: KeyEncoding,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'a str>,
}

#[derive(Serialize)]
struct RevocationOutput<'a> {
    key_id: &'a str,
    revoked_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
}
