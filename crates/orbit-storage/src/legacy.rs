use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use orbit_domain::MachineProtocol;

use crate::error::StorageError;

pub const DEFAULT_MAX_LEGACY_BYTES: usize = 24 * 1024 * 1024;

const KNOWN_SECTIONS: &[&str] = &[
    "groups",
    "machines",
    "commands",
    "commandLabels",
    "commandCategories",
    "commandGroups",
    "batchTasks",
    "composeSchedules",
    "composeScheduleHistory",
    "transferPartials",
    "routeCompareSnapshots",
    "tunnels",
    "trash",
    "trashPolicy",
    "trashPolicies",
    "reboots",
    "providers",
    "skills",
    "knowledge",
    "customTools",
    "tools",
    "toolOptions",
    "settingsOptions",
    "passwordHash",
    "vault",
    "settings",
];

const ARRAY_SECTIONS: &[&str] = &[
    "groups",
    "commands",
    "commandLabels",
    "commandCategories",
    "commandGroups",
    "batchTasks",
    "composeSchedules",
    "composeScheduleHistory",
    "transferPartials",
    "routeCompareSnapshots",
    "tunnels",
    "trash",
    "providers",
    "skills",
    "knowledge",
    "customTools",
    "tools",
    "toolOptions",
    "settingsOptions",
];

const OBJECT_SECTIONS: &[&str] = &["trashPolicy", "trashPolicies", "reboots", "vault"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportMode {
    #[default]
    RejectExisting,
    Replace,
}

impl ImportMode {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::RejectExisting => "reject_existing",
            Self::Replace => "replace",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOptions {
    pub mode: ImportMode,
    pub source_path: Option<String>,
    pub max_bytes: usize,
    pub app_version: Option<String>,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            mode: ImportMode::RejectExisting,
            source_path: None,
            max_bytes: DEFAULT_MAX_LEGACY_BYTES,
            app_version: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReport {
    pub document_id: String,
    pub source_sha256: String,
    pub source_path: Option<String>,
    pub source_schema: Option<i64>,
    pub app_version: Option<String>,
    pub already_imported: bool,
    pub machine_count: usize,
    pub group_count: usize,
    pub setting_count: usize,
    pub section_count: usize,
    pub known_sections: Vec<String>,
    pub unknown_sections: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseInfo {
    pub schema_version: i64,
    pub integrity_ok: bool,
    pub machine_count: usize,
    pub setting_count: usize,
    pub section_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupInfo {
    pub path: PathBuf,
    pub file_size_bytes: u64,
    pub database: DatabaseInfo,
}

#[derive(Debug)]
pub(crate) struct ParsedMachine {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: i64,
    pub username: String,
    pub auth_type: String,
    pub group_id: String,
    pub is_top: bool,
    pub position: i64,
    pub document_json: String,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum SectionKind {
    Known,
    Unknown,
}

impl SectionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Known => "known",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug)]
pub(crate) struct ParsedSection {
    pub name: String,
    pub kind: SectionKind,
    pub payload_json: String,
    pub item_count: Option<i64>,
}

#[derive(Debug)]
pub(crate) struct ParsedLegacy {
    pub sha256: String,
    pub raw_json: String,
    pub byte_length: usize,
    pub source_schema: Option<i64>,
    pub settings: Map<String, Value>,
    pub machines: Vec<ParsedMachine>,
    pub sections: Vec<ParsedSection>,
    pub known_sections: Vec<String>,
    pub unknown_sections: Vec<String>,
    pub group_count: usize,
    pub warnings: Vec<String>,
}

pub(crate) fn read_legacy_file(path: &Path, max_bytes: usize) -> Result<Vec<u8>, StorageError> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(StorageError::invalid_legacy(
            "LEGACY_UNSAFE_SOURCE",
            format!("legacy source must be a regular file: {}", path.display()),
        ));
    }
    if metadata.len() > max_bytes as u64 {
        return Err(StorageError::LegacyTooLarge {
            limit: max_bytes,
            actual: usize::try_from(metadata.len()).unwrap_or(usize::MAX),
        });
    }
    let mut file = fs::File::open(path)?;
    let limit = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX - 1)
        .saturating_add(1);
    let mut bytes = Vec::with_capacity(usize::try_from(metadata.len()).unwrap_or(0).min(max_bytes));
    file.by_ref().take(limit).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(StorageError::LegacyTooLarge {
            limit: max_bytes,
            actual: bytes.len(),
        });
    }
    Ok(bytes)
}

pub(crate) fn parse_legacy(
    raw_bytes: &[u8],
    max_bytes: usize,
) -> Result<ParsedLegacy, StorageError> {
    if raw_bytes.len() > max_bytes {
        return Err(StorageError::LegacyTooLarge {
            limit: max_bytes,
            actual: raw_bytes.len(),
        });
    }
    let raw_json = std::str::from_utf8(raw_bytes)
        .map_err(|_| {
            StorageError::invalid_legacy(
                "LEGACY_INVALID_UTF8",
                "legacy workspace must be valid UTF-8",
            )
        })?
        .to_owned();
    let root: Value = serde_json::from_str(&raw_json).map_err(|error| {
        StorageError::invalid_legacy(
            "LEGACY_INVALID_JSON",
            format!("legacy workspace is not valid JSON: {error}"),
        )
    })?;
    let object = root.as_object().ok_or_else(|| {
        StorageError::invalid_legacy(
            "LEGACY_INVALID_ROOT",
            "legacy workspace root must be a JSON object",
        )
    })?;

    let mut warnings = Vec::new();
    let source_schema = match object.get("schema") {
        None | Some(Value::Null) => None,
        Some(Value::Number(value)) => value.as_i64().or_else(|| {
            if value.as_u64().is_some() {
                warnings.push("source schema is outside the signed 64-bit range".to_owned());
            }
            None
        }),
        Some(_) => {
            warnings.push("source schema is not an integer".to_owned());
            None
        }
    };

    let settings = match object.get("settings") {
        None => Map::new(),
        Some(Value::Object(settings)) => settings.clone(),
        Some(_) => {
            return Err(StorageError::invalid_legacy(
                "LEGACY_INVALID_SETTINGS",
                "legacy workspace field 'settings' must be a JSON object",
            ));
        }
    };

    let raw_machines = match object.get("machines") {
        None => &[][..],
        Some(Value::Array(machines)) => machines.as_slice(),
        Some(_) => {
            return Err(StorageError::invalid_legacy(
                "LEGACY_INVALID_MACHINES",
                "legacy workspace field 'machines' must be a JSON array",
            ));
        }
    };
    let mut machine_ids = HashSet::with_capacity(raw_machines.len());
    let mut machines = Vec::with_capacity(raw_machines.len());
    for (index, machine) in raw_machines.iter().enumerate() {
        let parsed = parse_machine(machine, index)?;
        if !machine_ids.insert(parsed.id.clone()) {
            return Err(StorageError::invalid_legacy(
                "LEGACY_DUPLICATE_MACHINE_ID",
                format!(
                    "legacy workspace contains duplicate machine id '{}'",
                    parsed.id
                ),
            ));
        }
        machines.push(parsed);
    }

    for key in ARRAY_SECTIONS {
        if let Some(value) = object.get(*key)
            && !value.is_array()
        {
            warnings.push(format!(
                "known section '{key}' is not an array and was preserved as raw JSON"
            ));
        }
    }
    for key in OBJECT_SECTIONS {
        if let Some(value) = object.get(*key)
            && !value.is_object()
        {
            warnings.push(format!(
                "known section '{key}' is not an object and was preserved as raw JSON"
            ));
        }
    }

    let mut sections = Vec::new();
    let mut known_sections = Vec::new();
    let mut unknown_sections = Vec::new();
    let mut sorted_keys: Vec<&String> = object.keys().collect();
    sorted_keys.sort();
    for name in sorted_keys {
        if name == "schema" {
            continue;
        }
        let value = &object[name];
        let kind = if KNOWN_SECTIONS.contains(&name.as_str()) {
            known_sections.push(name.clone());
            SectionKind::Known
        } else {
            unknown_sections.push(name.clone());
            SectionKind::Unknown
        };
        let item_count = match value {
            Value::Array(items) => Some(i64::try_from(items.len()).unwrap_or(i64::MAX)),
            Value::Object(items) => Some(i64::try_from(items.len()).unwrap_or(i64::MAX)),
            _ => None,
        };
        sections.push(ParsedSection {
            name: name.clone(),
            kind,
            payload_json: serde_json::to_string(value)?,
            item_count,
        });
    }

    let group_count = object
        .get("groups")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    Ok(ParsedLegacy {
        sha256: sha256_hex(raw_bytes),
        raw_json,
        byte_length: raw_bytes.len(),
        source_schema,
        settings,
        machines,
        sections,
        known_sections,
        unknown_sections,
        group_count,
        warnings,
    })
}

fn parse_machine(value: &Value, index: usize) -> Result<ParsedMachine, StorageError> {
    let object = value.as_object().ok_or_else(|| {
        StorageError::invalid_legacy(
            "LEGACY_INVALID_MACHINE",
            format!("machine at index {index} must be a JSON object"),
        )
    })?;
    let id = coerce_id(object.get("id")).ok_or_else(|| {
        StorageError::invalid_legacy(
            "LEGACY_INVALID_MACHINE",
            format!("machine at index {index} is missing a non-empty string or numeric id"),
        )
    })?;
    let name = string_field(object.get("name"), "");
    let host = if object.contains_key("ip") {
        string_field(object.get("ip"), "")
    } else {
        string_field(object.get("host"), "")
    };
    let protocol_raw = string_field(
        object
            .get("protocol")
            .or_else(|| object.get("protocolType")),
        "ssh",
    );
    let protocol = MachineProtocol::parse(Some(&protocol_raw)).map_err(|error| {
        StorageError::invalid_legacy("LEGACY_INVALID_MACHINE", error.message.as_str())
    })?;
    let port = parse_port(object.get("port"), protocol.default_port())?;
    let username = if object.contains_key("userName") {
        string_field(object.get("userName"), "root")
    } else {
        string_field(object.get("user"), "root")
    };
    let username = if username.trim().is_empty() {
        "root".to_owned()
    } else {
        username.trim().to_owned()
    };
    let auth_type = canonical_auth_type(&string_field(object.get("authType"), "password"));
    let group_id = string_field(object.get("groupId"), "");
    let is_top = parse_bool(object.get("isTop").or_else(|| object.get("top")));
    let position = parse_i64(object.get("position").or_else(|| object.get("sort")))
        .unwrap_or(i64::try_from(index).unwrap_or(i64::MAX));
    Ok(ParsedMachine {
        id,
        name: name.trim().to_owned(),
        host: host.trim().to_owned(),
        port,
        username,
        auth_type,
        group_id,
        is_top,
        position,
        document_json: serde_json::to_string(value)?,
    })
}

fn coerce_id(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(value) if !value.trim().is_empty() => Some(value.trim().to_owned()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

fn string_field(value: Option<&Value>, fallback: &str) -> String {
    match value {
        None | Some(Value::Null) => fallback.to_owned(),
        Some(Value::String(value)) => value.clone(),
        Some(Value::Number(value)) => value.to_string(),
        Some(Value::Bool(value)) => value.to_string(),
        Some(Value::Array(_) | Value::Object(_)) => fallback.to_owned(),
    }
}

fn parse_port(value: Option<&Value>, default_port: u16) -> Result<i64, StorageError> {
    let port = match value {
        None | Some(Value::Null) => i64::from(default_port),
        Some(Value::Number(value)) => value.as_i64().ok_or_else(|| {
            StorageError::invalid_legacy(
                "LEGACY_INVALID_MACHINE",
                "machine port must be an integer",
            )
        })?,
        Some(Value::String(value)) if value.trim().is_empty() => i64::from(default_port),
        Some(Value::String(value)) => value.trim().parse::<i64>().map_err(|_| {
            StorageError::invalid_legacy(
                "LEGACY_INVALID_MACHINE",
                "machine port must be an integer",
            )
        })?,
        Some(_) => {
            return Err(StorageError::invalid_legacy(
                "LEGACY_INVALID_MACHINE",
                "machine port must be an integer",
            ));
        }
    };
    if !(1..=65535).contains(&port) {
        return Err(StorageError::invalid_legacy(
            "LEGACY_INVALID_MACHINE",
            "machine port must be between 1 and 65535",
        ));
    }
    Ok(port)
}

fn parse_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(value) => value.as_i64(),
        Value::String(value) => value.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn parse_bool(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(value)) => *value,
        Some(Value::Number(value)) => value.as_i64() == Some(1),
        Some(Value::String(value)) => {
            matches!(value.trim().to_ascii_lowercase().as_str(), "true" | "1")
        }
        _ => false,
    }
}

fn canonical_auth_type(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "" | "pass" | "password" => "password".to_owned(),
        "publickey" | "private_key" | "key" => "key".to_owned(),
        other => other.to_owned(),
    }
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut output, "{byte:02x}");
    }
    output
}
