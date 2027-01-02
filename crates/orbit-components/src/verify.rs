use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;

use sha2::{Digest as _, Sha256};

use crate::error::ComponentError;
use crate::limits::ComponentLimits;
use crate::manifest::{
    MANIFEST_FILE_NAME, Manifest, SIGNATURE_FILE_NAME, is_reserved_package_path,
};
use crate::path::relative_path_components;
use crate::signature::{
    SignatureEnvelope, TrustStore, VerifiedSignature, verify_manifest_signature,
};
use crate::zip::{CompressionMethod, ZipArchive};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignaturePolicy {
    Required,
    Optional,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationPolicy {
    pub limits: ComponentLimits,
    pub signature_policy: SignaturePolicy,
    pub now_unix_seconds: u64,
}

impl VerificationPolicy {
    pub fn required(now_unix_seconds: u64) -> Self {
        Self {
            limits: ComponentLimits::default(),
            signature_policy: SignaturePolicy::Required,
            now_unix_seconds,
        }
    }

    pub fn optional(now_unix_seconds: u64) -> Self {
        Self {
            limits: ComponentLimits::default(),
            signature_policy: SignaturePolicy::Optional,
            now_unix_seconds,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationReport {
    pub manifest: Manifest,
    pub file_count: usize,
    pub total_uncompressed_bytes: u64,
    pub package_size_bytes: u64,
    pub signature: Option<VerifiedSignature>,
}

impl VerificationReport {
    pub const fn is_signed(&self) -> bool {
        self.signature.is_some()
    }
}

pub fn verify_package(
    package: &[u8],
    trust: Option<&TrustStore>,
    policy: &VerificationPolicy,
) -> Result<VerificationReport, ComponentError> {
    verify_package_internal(package, trust, policy, None)
}

pub(crate) fn preflight_package(
    package: &[u8],
    trust: Option<&TrustStore>,
    policy: &VerificationPolicy,
) -> Result<VerificationReport, ComponentError> {
    let inspected = inspect_package(package, trust, policy)?;
    let total_uncompressed_bytes = inspected
        .manifest
        .files
        .iter()
        .try_fold(0_u64, |total, file| total.checked_add(file.size))
        .ok_or(ComponentError::TotalSizeTooLarge)?;
    Ok(VerificationReport {
        file_count: inspected.manifest.files.len(),
        total_uncompressed_bytes,
        package_size_bytes: package.len() as u64,
        manifest: inspected.manifest,
        signature: inspected.signature,
    })
}

pub(crate) fn verify_package_internal(
    package: &[u8],
    trust: Option<&TrustStore>,
    policy: &VerificationPolicy,
    extract_root: Option<&Path>,
) -> Result<VerificationReport, ComponentError> {
    if let Some(root) = extract_root {
        let metadata = fs::symlink_metadata(root)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(ComponentError::UnsafeStorePath);
        }
    }

    let inspected = inspect_package(package, trust, policy)?;
    let archive = inspected.archive;
    let manifest = inspected.manifest;
    let mut total_uncompressed_bytes = 0_u64;
    for file in &manifest.files {
        let index = archive
            .entry_index(&file.path)
            .ok_or(ComponentError::MissingPayloadFile)?;
        let mut hasher = Sha256::new();
        let mut output = match extract_root {
            Some(root) => Some(create_output_file(root, &file.path)?),
            None => None,
        };
        archive.decode_entry(
            index,
            &policy.limits,
            policy.limits.max_single_file_bytes,
            |chunk| {
                hasher.update(chunk);
                if let Some(file) = output.as_mut() {
                    file.write_all(chunk)?;
                }
                Ok(())
            },
        )?;
        if let Some(file) = output.as_mut() {
            file.sync_all()?;
        }
        let digest = hex::encode(hasher.finalize());
        if digest != file.sha256 {
            return Err(ComponentError::FileHashMismatch);
        }
        total_uncompressed_bytes = total_uncompressed_bytes
            .checked_add(file.size)
            .ok_or(ComponentError::TotalSizeTooLarge)?;
    }

    Ok(VerificationReport {
        file_count: manifest.files.len(),
        total_uncompressed_bytes,
        package_size_bytes: package.len() as u64,
        manifest,
        signature: inspected.signature,
    })
}

struct InspectedPackage<'a> {
    archive: ZipArchive<'a>,
    manifest: Manifest,
    signature: Option<VerifiedSignature>,
}

fn inspect_package<'a>(
    package: &'a [u8],
    trust: Option<&TrustStore>,
    policy: &VerificationPolicy,
) -> Result<InspectedPackage<'a>, ComponentError> {
    let archive = ZipArchive::parse(package, &policy.limits)?;
    let manifest_index = archive
        .entry_index(MANIFEST_FILE_NAME)
        .ok_or(ComponentError::MissingManifest)?;
    let manifest_raw = archive
        .read_entry_vec(
            manifest_index,
            &policy.limits,
            policy.limits.max_manifest_bytes as u64,
        )
        .map_err(|error| match error {
            ComponentError::DecompressionLimitExceeded => ComponentError::ManifestTooLarge,
            other => other,
        })?;
    let manifest = Manifest::from_json_with_limits(&manifest_raw, &policy.limits)?;

    let signature_index = archive.entry_index(SIGNATURE_FILE_NAME);
    let verified_signature = match signature_index {
        Some(index) => {
            let signature_raw = archive
                .read_entry_vec(
                    index,
                    &policy.limits,
                    policy.limits.max_signature_bytes as u64,
                )
                .map_err(|error| match error {
                    ComponentError::DecompressionLimitExceeded => {
                        ComponentError::InvalidSignatureJson
                    }
                    other => other,
                })?;
            let envelope =
                SignatureEnvelope::from_json_with_limits(&signature_raw, &policy.limits)?;
            let trust = trust.ok_or(ComponentError::TrustStoreRequired)?;
            Some(verify_manifest_signature(
                &envelope,
                &manifest_raw,
                trust,
                policy.now_unix_seconds,
            )?)
        }
        None if policy.signature_policy == SignaturePolicy::Required => {
            return Err(ComponentError::MissingSignature);
        }
        None => None,
    };

    verify_entry_set(&archive, &manifest)?;
    for file in &manifest.files {
        let index = archive
            .entry_index(&file.path)
            .ok_or(ComponentError::MissingPayloadFile)?;
        let entry = &archive.entries()[index];
        if entry.uncompressed_size != file.size {
            return Err(ComponentError::FileSizeMismatch);
        }
        validate_declared_compression(
            entry.method,
            entry.compressed_size,
            entry.uncompressed_size,
            policy.limits.max_compression_ratio,
        )?;
    }

    Ok(InspectedPackage {
        archive,
        manifest,
        signature: verified_signature,
    })
}

fn verify_entry_set(archive: &ZipArchive<'_>, manifest: &Manifest) -> Result<(), ComponentError> {
    let expected = manifest
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect::<BTreeSet<_>>();
    let mut seen = BTreeSet::new();

    for entry in archive.entries() {
        if entry.name == MANIFEST_FILE_NAME || entry.name == SIGNATURE_FILE_NAME {
            continue;
        }
        if is_reserved_package_path(&entry.name) {
            return Err(ComponentError::UnexpectedArchiveEntry);
        }
        if !expected.contains(entry.name.as_str()) {
            return Err(ComponentError::UnexpectedArchiveEntry);
        }
        if !seen.insert(entry.name.as_str()) {
            return Err(ComponentError::DuplicateArchiveEntry);
        }
    }
    if seen.len() != expected.len() {
        return Err(ComponentError::MissingPayloadFile);
    }
    Ok(())
}

fn validate_declared_compression(
    method: CompressionMethod,
    compressed_size: u64,
    uncompressed_size: u64,
    max_ratio: u64,
) -> Result<(), ComponentError> {
    if method == CompressionMethod::Stored && compressed_size != uncompressed_size {
        return Err(ComponentError::FileSizeMismatch);
    }
    if uncompressed_size > 0 {
        let within_ratio = compressed_size != 0
            && compressed_size
                .checked_mul(max_ratio)
                .is_none_or(|maximum| uncompressed_size <= maximum);
        if !within_ratio {
            return Err(ComponentError::CompressionRatioExceeded);
        }
    }
    Ok(())
}

fn create_output_file(root: &Path, relative_path: &str) -> Result<File, ComponentError> {
    let components = relative_path_components(relative_path).collect::<Vec<_>>();
    let Some((file_name, parents)) = components.split_last() else {
        return Err(ComponentError::UnsafeStorePath);
    };
    let mut directory = root.to_path_buf();
    for component in parents {
        directory.push(component);
        match fs::symlink_metadata(&directory) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || !metadata.is_dir() {
                    return Err(ComponentError::UnsafeStorePath);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&directory)?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    directory.push(file_name);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&directory)?;
    Ok(file)
}
