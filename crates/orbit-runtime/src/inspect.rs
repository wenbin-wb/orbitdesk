use std::fs;
use std::path::Path;

use orbit_storage::{DEFAULT_MAX_LEGACY_BYTES, Storage, VaultEnvelope, WorkspaceSecurity};
use serde_json::Value;

use crate::error::RuntimeError;
use crate::runtime::RuntimePaths;

#[derive(Debug)]
pub(crate) struct Inspection {
    pub security: WorkspaceSecurity,
    pub needs_import: bool,
    pub legacy_encrypted: bool,
    pub database_encrypted: bool,
}

impl Inspection {
    pub fn has_encrypted_secrets(&self) -> bool {
        self.legacy_encrypted || self.database_encrypted
    }
}

pub(crate) fn inspect_workspace(paths: &RuntimePaths) -> Result<Inspection, RuntimeError> {
    let database_exists = optional_regular_file(&paths.database)?;
    let (database_security, database_content, database_encrypted) = if database_exists {
        let storage = Storage::open(&paths.database)?;
        let security = storage.security_sections()?;
        let content = database_has_content(&storage)?;
        let encrypted = database_has_encrypted_secrets(&storage)?;
        let plaintext = database_plaintext_secret_fields(&storage)?;
        if !plaintext.is_empty() {
            return Err(RuntimeError::InvalidLegacy(format!(
                "database contains plaintext credential fields: {}",
                plaintext.join(", ")
            )));
        }
        (security, content, encrypted)
    } else {
        (empty_security(), false, false)
    };

    let legacy_exists = optional_regular_file(&paths.legacy_json)?;
    let legacy = if legacy_exists {
        Some(read_legacy_document(&paths.legacy_json)?)
    } else {
        None
    };
    if let Some(legacy) = &legacy
        && !legacy.plaintext_secrets.is_empty()
    {
        return Err(RuntimeError::InvalidLegacy(format!(
            "legacy workspace contains plaintext credential fields: {}",
            legacy.plaintext_secrets.join(", ")
        )));
    }

    let database_has_security = !security_is_empty(&database_security);
    if database_content || database_has_security {
        let needs_import = !database_content && legacy.is_some();
        let legacy_encrypted = needs_import
            && legacy
                .as_ref()
                .is_some_and(|document| document.encrypted_secrets);
        return Ok(Inspection {
            security: database_security,
            needs_import,
            legacy_encrypted,
            database_encrypted,
        });
    }

    if let Some(legacy) = legacy {
        return Ok(Inspection {
            security: legacy.security,
            needs_import: true,
            legacy_encrypted: legacy.encrypted_secrets,
            database_encrypted,
        });
    }

    Ok(Inspection {
        security: empty_security(),
        needs_import: false,
        legacy_encrypted: false,
        database_encrypted,
    })
}

pub(crate) fn security_is_empty(security: &WorkspaceSecurity) -> bool {
    security.password_hash.is_none() && security.vault.is_none()
}

pub(crate) fn empty_security() -> WorkspaceSecurity {
    WorkspaceSecurity {
        password_hash: None,
        vault: None,
    }
}

pub(crate) fn optional_regular_file(path: &Path) -> Result<bool, RuntimeError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() {
                return Err(RuntimeError::invalid_path(
                    path,
                    "path must not be a symbolic link",
                ));
            }
            if !metadata.file_type().is_file() {
                return Err(RuntimeError::invalid_path(
                    path,
                    "path must be a regular file",
                ));
            }
            Ok(true)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(RuntimeError::io("inspect path", path, error)),
    }
}

struct LegacyDocument {
    security: WorkspaceSecurity,
    encrypted_secrets: bool,
    plaintext_secrets: Vec<String>,
}

fn read_legacy_document(path: &Path) -> Result<LegacyDocument, RuntimeError> {
    let metadata =
        fs::metadata(path).map_err(|error| RuntimeError::io("read metadata", path, error))?;
    if metadata.len() > DEFAULT_MAX_LEGACY_BYTES as u64 {
        return Err(RuntimeError::InvalidLegacy(format!(
            "legacy workspace exceeds {} bytes",
            DEFAULT_MAX_LEGACY_BYTES
        )));
    }
    let bytes =
        fs::read(path).map_err(|error| RuntimeError::io("read legacy workspace", path, error))?;
    if bytes.len() > DEFAULT_MAX_LEGACY_BYTES {
        return Err(RuntimeError::InvalidLegacy(format!(
            "legacy workspace exceeds {} bytes",
            DEFAULT_MAX_LEGACY_BYTES
        )));
    }
    let raw = std::str::from_utf8(&bytes).map_err(|_| {
        RuntimeError::InvalidLegacy("legacy workspace is not valid UTF-8".to_owned())
    })?;
    let root: Value = serde_json::from_str(raw)
        .map_err(|error| RuntimeError::InvalidLegacy(format!("legacy JSON is invalid: {error}")))?;
    let object = root.as_object().ok_or_else(|| {
        RuntimeError::InvalidLegacy("legacy workspace root must be an object".to_owned())
    })?;

    let password_hash = match object.get("passwordHash") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) if value.trim().is_empty() => None,
        Some(Value::String(value)) => Some(value.trim().to_owned()),
        Some(_) => {
            return Err(RuntimeError::InvalidSecurity(
                "legacy passwordHash must be a string or null".to_owned(),
            ));
        }
    };
    let vault = match object.get("vault") {
        None | Some(Value::Null) => None,
        Some(Value::Object(_)) => {
            let value = object.get("vault").cloned().unwrap_or(Value::Null);
            let envelope: VaultEnvelope = serde_json::from_value(value).map_err(|error| {
                RuntimeError::InvalidSecurity(format!("legacy vault is invalid: {error}"))
            })?;
            envelope.validate_format().map_err(|error| {
                RuntimeError::InvalidSecurity(format!("legacy vault is invalid: {error}"))
            })?;
            Some(envelope)
        }
        Some(_) => {
            return Err(RuntimeError::InvalidSecurity(
                "legacy vault must be an object or null".to_owned(),
            ));
        }
    };

    Ok(LegacyDocument {
        security: WorkspaceSecurity {
            password_hash,
            vault,
        },
        encrypted_secrets: contains_encrypted_secret(&root),
        plaintext_secrets: workspace_plaintext_secret_fields(&root),
    })
}

fn database_has_content(storage: &Storage) -> Result<bool, RuntimeError> {
    Ok(storage.source_sha256()?.is_some()
        || !storage.machine_documents()?.is_empty()
        || !storage.settings_snapshot()?.is_empty()
        || !storage.sections()?.is_empty())
}

fn database_has_encrypted_secrets(storage: &Storage) -> Result<bool, RuntimeError> {
    if storage
        .machine_documents()?
        .iter()
        .any(contains_encrypted_secret)
    {
        return Ok(true);
    }
    for (section, _) in storage.sections()? {
        if let Some(payload) = storage.section_payload(&section)?
            && contains_encrypted_secret(&payload)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn contains_encrypted_secret(value: &Value) -> bool {
    match value {
        Value::Object(object) => object.iter().any(|(key, value)| {
            let key = key.to_ascii_lowercase();
            let encrypted_key = key.ends_with("enc") || key.ends_with("_enc");
            (encrypted_key && value.as_str().is_some_and(|text| !text.trim().is_empty()))
                || contains_encrypted_secret(value)
        }),
        Value::Array(items) => items.iter().any(contains_encrypted_secret),
        _ => false,
    }
}

fn database_plaintext_secret_fields(storage: &Storage) -> Result<Vec<String>, RuntimeError> {
    let mut fields = Vec::new();
    for (index, machine) in storage.machine_documents()?.iter().enumerate() {
        collect_object_secrets(
            machine,
            MACHINE_PLAINTEXT_FIELDS,
            &format!("machines[{index}]"),
            &mut fields,
        );
    }
    if let Some(providers) = storage.section_payload("providers")? {
        collect_array_object_secrets(
            &providers,
            PROVIDER_PLAINTEXT_FIELDS,
            "providers",
            &mut fields,
        );
    }
    if let Some(settings) = storage
        .settings_snapshot()?
        .get("githubSync")
        .and_then(Value::as_object)
    {
        collect_map_secrets(
            settings,
            SYNC_PLAINTEXT_FIELDS,
            "settings.githubSync",
            &mut fields,
        );
    }
    if let Some(settings) = storage.section_payload("settings")?
        && let Some(sync) = settings
            .as_object()
            .and_then(|object| object.get("githubSync"))
            .and_then(Value::as_object)
    {
        collect_map_secrets(
            sync,
            SYNC_PLAINTEXT_FIELDS,
            "settings.githubSync",
            &mut fields,
        );
    }
    Ok(fields)
}

fn workspace_plaintext_secret_fields(root: &Value) -> Vec<String> {
    let mut fields = Vec::new();
    if let Some(machines) = root.get("machines") {
        collect_array_object_secrets(machines, MACHINE_PLAINTEXT_FIELDS, "machines", &mut fields);
    }
    if let Some(providers) = root.get("providers") {
        collect_array_object_secrets(
            providers,
            PROVIDER_PLAINTEXT_FIELDS,
            "providers",
            &mut fields,
        );
    }
    if let Some(sync) = root
        .get("settings")
        .and_then(Value::as_object)
        .and_then(|settings| settings.get("githubSync"))
        .and_then(Value::as_object)
    {
        collect_map_secrets(
            sync,
            SYNC_PLAINTEXT_FIELDS,
            "settings.githubSync",
            &mut fields,
        );
    }
    fields
}

const MACHINE_PLAINTEXT_FIELDS: &[&str] = &[
    "authValue",
    "password",
    "keyPass",
    "sudoPassword",
    "privateKey",
    "passphrase",
];
const PROVIDER_PLAINTEXT_FIELDS: &[&str] = &["api_key", "apiKey"];
const SYNC_PLAINTEXT_FIELDS: &[&str] =
    &["token", "passphrase", "webdavPassword", "s3SecretAccessKey"];

fn collect_array_object_secrets(
    value: &Value,
    secret_fields: &[&str],
    prefix: &str,
    output: &mut Vec<String>,
) {
    let Some(items) = value.as_array() else {
        return;
    };
    for (index, item) in items.iter().enumerate() {
        collect_object_secrets(item, secret_fields, &format!("{prefix}[{index}]"), output);
    }
}

fn collect_object_secrets(
    value: &Value,
    secret_fields: &[&str],
    prefix: &str,
    output: &mut Vec<String>,
) {
    let Some(object) = value.as_object() else {
        return;
    };
    collect_map_secrets(object, secret_fields, prefix, output);
}

fn collect_map_secrets(
    object: &serde_json::Map<String, Value>,
    secret_fields: &[&str],
    prefix: &str,
    output: &mut Vec<String>,
) {
    for field in secret_fields {
        if object
            .get(*field)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
        {
            output.push(format!("{prefix}.{field}"));
        }
    }
}
