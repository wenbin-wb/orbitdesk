use std::collections::BTreeSet;

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize};

use crate::error::ComponentError;
use crate::limits::ComponentLimits;
use crate::path::{validate_component_id, validate_relative_path};
use crate::version::Version;

pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
pub const MANIFEST_FILE_NAME: &str = "manifest.json";
pub const SIGNATURE_FILE_NAME: &str = "signature.json";
const UNSUPPORTED_MANIFEST_SCHEMA: &str = "unsupported manifest schema version";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Manifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub version: Version,
    pub min_app_version: Version,
    pub entry: String,
    pub description: String,
    pub files: Vec<ManifestFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestWire {
    schema_version: u32,
    id: String,
    name: String,
    version: Version,
    min_app_version: Version,
    entry: String,
    description: String,
    files: Vec<ManifestFile>,
}

impl<'de> Deserialize<'de> for Manifest {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = ManifestWire::deserialize(deserializer)?;
        if wire.schema_version != MANIFEST_SCHEMA_VERSION {
            return Err(de::Error::custom(UNSUPPORTED_MANIFEST_SCHEMA));
        }
        Ok(Self {
            schema_version: wire.schema_version,
            id: wire.id,
            name: wire.name,
            version: wire.version,
            min_app_version: wire.min_app_version,
            entry: wire.entry,
            description: wire.description,
            files: wire.files,
        })
    }
}

impl Manifest {
    pub fn from_json(bytes: &[u8]) -> Result<Self, ComponentError> {
        Self::from_json_with_limits(bytes, &ComponentLimits::default())
    }

    pub fn from_json_with_limits(
        bytes: &[u8],
        limits: &ComponentLimits,
    ) -> Result<Self, ComponentError> {
        if bytes.len() > limits.max_manifest_bytes {
            return Err(ComponentError::ManifestTooLarge);
        }
        let manifest: Self = serde_json::from_slice(bytes).map_err(|error| {
            if error.to_string().contains(UNSUPPORTED_MANIFEST_SCHEMA) {
                ComponentError::UnsupportedManifestSchema
            } else {
                ComponentError::InvalidManifestJson
            }
        })?;
        manifest.validate_with_limits(limits)?;
        Ok(manifest)
    }

    pub fn to_json(&self) -> Result<Vec<u8>, ComponentError> {
        serde_json::to_vec(self).map_err(|_| ComponentError::SerializationFailed)
    }

    pub fn to_json_pretty(&self) -> Result<String, ComponentError> {
        serde_json::to_string_pretty(self).map_err(|_| ComponentError::SerializationFailed)
    }

    pub fn validate(&self) -> Result<(), ComponentError> {
        self.validate_with_limits(&ComponentLimits::default())
    }

    pub fn validate_with_limits(&self, limits: &ComponentLimits) -> Result<(), ComponentError> {
        if self.schema_version != MANIFEST_SCHEMA_VERSION {
            return Err(ComponentError::UnsupportedManifestSchema);
        }
        validate_component_id(&self.id, limits.max_component_id_bytes)?;
        validate_name(&self.name, limits.max_name_bytes)?;
        validate_description(&self.description, limits.max_description_bytes)?;
        validate_version_limit(&self.version, limits.max_version_bytes)?;
        validate_version_limit(&self.min_app_version, limits.max_version_bytes)?;
        validate_relative_path(&self.entry, limits.max_path_bytes)
            .map_err(|_| ComponentError::InvalidEntry)?;
        if is_reserved_package_path(&self.entry) {
            return Err(ComponentError::InvalidEntry);
        }

        if self.files.len() > limits.max_manifest_files {
            return Err(ComponentError::TooManyFiles);
        }

        let mut paths = BTreeSet::new();
        let mut folded_paths = BTreeSet::new();
        let mut total_size = 0_u64;
        for file in &self.files {
            if is_reserved_package_path(&file.path) {
                return Err(ComponentError::ReservedManifestPath);
            }
            validate_relative_path(&file.path, limits.max_path_bytes)?;
            if !paths.insert(file.path.as_str()) || !folded_paths.insert(file.path.to_lowercase()) {
                return Err(ComponentError::DuplicateManifestPath);
            }
            if file.size > limits.max_single_file_bytes {
                return Err(ComponentError::SingleFileTooLarge);
            }
            total_size = total_size
                .checked_add(file.size)
                .ok_or(ComponentError::TotalSizeTooLarge)?;
            if total_size > limits.max_total_uncompressed_bytes {
                return Err(ComponentError::TotalSizeTooLarge);
            }
            if !is_sha256_hex(&file.sha256) {
                return Err(ComponentError::InvalidFileHash);
            }
        }
        if !paths.contains(self.entry.as_str()) {
            return Err(ComponentError::InvalidEntry);
        }
        Ok(())
    }
}

fn validate_version_limit(version: &Version, max_bytes: usize) -> Result<(), ComponentError> {
    if version.encoded_len() > max_bytes {
        Err(ComponentError::VersionTooLong)
    } else {
        Ok(())
    }
}

fn validate_name(name: &str, max_bytes: usize) -> Result<(), ComponentError> {
    if name.trim().is_empty() || name.len() > max_bytes || name.chars().any(char::is_control) {
        Err(ComponentError::InvalidComponentName)
    } else {
        Ok(())
    }
}

fn validate_description(description: &str, max_bytes: usize) -> Result<(), ComponentError> {
    if description.len() > max_bytes || description.contains('\0') {
        Err(ComponentError::InvalidDescription)
    } else {
        Ok(())
    }
}

pub fn is_reserved_package_path(path: &str) -> bool {
    let first = path.split('/').next().unwrap_or(path);
    first.eq_ignore_ascii_case(MANIFEST_FILE_NAME)
        || first.eq_ignore_ascii_case(SIGNATURE_FILE_NAME)
}

pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}
