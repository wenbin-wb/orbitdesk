//! Offline component package verification and transactional storage.
//!
//! This crate is intentionally file-only: it validates, extracts, installs,
//! rolls back, and removes component payloads without executing package
//! contents. Archives support only stored and raw-deflate entries; encrypted,
//! multi-disk, and ZIP64 archives are rejected.
//!
//! # Package layout
//!
//! A package is a ZIP archive containing:
//!
//! - `manifest.json`, with schema version `1`, component metadata, semantic
//!   versions, an entry path, and a complete payload file list (`path`, `size`,
//!   and lowercase SHA-256).
//! - optional `signature.json`, with schema version `1`, algorithm `ed25519`,
//!   `key_id`, the encoded 64-byte signature, `issued_at`, `expires_at`, and an
//!   optional `revocation_reason`.
//! - exactly the payload files declared by the manifest. Metadata and payload
//!   paths are relative, slash-separated, ASCII/UTF-8 safe paths without
//!   traversal, drive prefixes, control characters, or Windows reserved names.
//!
//! # Signing domain
//!
//! Ed25519 signs `SIGNING_DOMAIN || manifest_raw`, where `SIGNING_DOMAIN` is the
//! exact byte string [`SIGNING_DOMAIN`] (`b"orbitdesk.component.manifest.v1\0"`).
//! The signature covers the original `manifest.json` bytes, not their parsed
//! representation. Trust bundles use schema version `1` and contain public keys
//! (`key_id`, `public_key`, `public_key_encoding`, optional `note`) plus
//! revocations (`key_id`, `revoked_at`, optional `reason`). Private keys are
//! never accepted or emitted. Once a key ID appears in the revocation list it is
//! rejected, regardless of the signature timestamp; timestamps are Unix seconds,
//! with `issued_at <= now < expires_at`.
//!
//! # Storage layout and transactions
//!
//! [`ComponentStore`] keeps managed state under `<data_dir>/components`:
//!
//! - `components/<component_id>/state.json` records current and previous
//!   releases.
//! - `components/<component_id>/releases/<generation>/` stores verified payload
//!   files.
//! - `components/<component_id>/staging/<generation>/` is transaction scratch
//!   space; payloads are verified, synced, and renamed into `releases` before a
//!   temporary state file atomically replaces `state.json`.
//! - `trash/` receives atomically renamed removed component directories for
//!   later cleanup; `.lock` is an advisory process lock.
//!
//! Every mutation takes the lock, recovers orphan staging/releases, and applies
//! default no-downgrade/no-overwrite version policy unless explicit
//! [`InstallOptions::force`] is set. Rollback verifies both current and previous
//! payload hashes before swapping state.

pub mod error;
pub mod limits;
pub mod manifest;
pub mod path;
pub mod signature;
pub mod store;
pub mod verify;
pub mod version;
mod zip;

pub use error::ComponentError;
pub use limits::ComponentLimits;
pub use manifest::{
    MANIFEST_FILE_NAME, MANIFEST_SCHEMA_VERSION, Manifest, ManifestFile, SIGNATURE_FILE_NAME,
    is_reserved_package_path, is_sha256_hex,
};
pub use path::{PathViolation, validate_component_id, validate_relative_path};
pub use signature::{
    KeyEncoding, PUBLIC_KEY_LENGTH, SIGNATURE_LENGTH, SIGNATURE_SCHEMA_VERSION, SIGNING_DOMAIN,
    SignatureEncoding, SignatureEnvelope, TRUST_SCHEMA_VERSION, TrustStore, VerifiedSignature,
    manifest_signing_message, verify_manifest_signature,
};
pub use store::{
    ComponentStatus, ComponentStore, InstallOptions, InstalledRelease, RecoveryReport,
    RemovedComponent,
};
pub use verify::{SignaturePolicy, VerificationPolicy, VerificationReport, verify_package};
pub use version::{DEFAULT_MAX_VERSION_BYTES, Version, VersionError};

#[cfg(test)]
mod tests;
