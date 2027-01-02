use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::EnvelopeError;
use crate::sync::{
    SYNC_PAYLOAD_FORMAT, SYNC_PAYLOAD_VERSION, SyncEnvelope, decrypt_sync_payload,
    encrypt_sync_payload,
};

pub const RECORD_DOCUMENT_FORMAT: &str = "orbitdesk-sync-records";
pub const RECORD_DOCUMENT_VERSION: u32 = 1;
pub const TOMBSTONE_RETENTION_MS: i64 = 90 * 24 * 60 * 60 * 1_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HybridLogicalClock {
    pub wall_ms: i64,
    pub counter: u32,
    pub device_id: String,
}

impl HybridLogicalClock {
    pub fn new(wall_ms: i64, counter: u32, device_id: impl Into<String>) -> Self {
        Self {
            wall_ms,
            counter,
            device_id: device_id.into(),
        }
    }

    pub fn key(&self) -> (i64, u32, &str) {
        (self.wall_ms, self.counter, self.device_id.as_str())
    }
}

impl Ord for HybridLogicalClock {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key().cmp(&other.key())
    }
}

impl PartialOrd for HybridLogicalClock {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Advances a hybrid logical clock for one local mutation.
pub fn tick_clock(
    local: Option<&HybridLogicalClock>,
    remote: Option<&HybridLogicalClock>,
    now_ms: i64,
    device_id: &str,
) -> HybridLogicalClock {
    let local_wall = local.map_or(i64::MIN, |clock| clock.wall_ms);
    let remote_wall = remote.map_or(i64::MIN, |clock| clock.wall_ms);
    let wall_ms = now_ms.max(local_wall).max(remote_wall);
    let counter = if wall_ms == local_wall && wall_ms == remote_wall {
        local
            .map_or(0, |clock| clock.counter)
            .max(remote.map_or(0, |clock| clock.counter))
            .saturating_add(1)
    } else if wall_ms == local_wall {
        local.map_or(0, |clock| clock.counter).saturating_add(1)
    } else if wall_ms == remote_wall {
        remote.map_or(0, |clock| clock.counter).saturating_add(1)
    } else {
        0
    };
    HybridLogicalClock::new(wall_ms, counter, device_id)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncScopes {
    pub machines: bool,
    pub settings: bool,
    pub snippets: bool,
    pub notes: bool,
    pub proxies: bool,
    pub forwards: bool,
    pub known_hosts: bool,
    pub ai: bool,
    pub workspace: bool,
    pub credentials: bool,
}

impl SyncScopes {
    pub fn safe_default() -> Self {
        Self {
            machines: true,
            settings: true,
            snippets: true,
            notes: true,
            proxies: true,
            forwards: true,
            known_hosts: true,
            ai: true,
            workspace: true,
            credentials: false,
        }
    }

    pub fn merge(&self, other: &Self) -> Self {
        Self {
            machines: self.machines || other.machines,
            settings: self.settings || other.settings,
            snippets: self.snippets || other.snippets,
            notes: self.notes || other.notes,
            proxies: self.proxies || other.proxies,
            forwards: self.forwards || other.forwards,
            known_hosts: self.known_hosts || other.known_hosts,
            ai: self.ai || other.ai,
            workspace: self.workspace || other.workspace,
            credentials: self.credentials && other.credentials,
        }
    }

    pub fn allows(&self, collection: &str) -> bool {
        match collection.trim().to_ascii_lowercase().as_str() {
            "machines" | "nodes" => self.machines,
            "settings" => self.settings,
            "snippets" | "commands" => self.snippets,
            "notes" => self.notes,
            "proxies" => self.proxies,
            "forwards" | "tunnels" => self.forwards,
            "known_hosts" | "knownhosts" => self.known_hosts,
            "ai" | "aiproviders" | "aisessions" | "knowledge" | "tools" => self.ai,
            "workspace" | "workspaces" | "tasks" | "trash" | "apps" => self.workspace,
            "credentials" | "secrets" => self.credentials,
            _ => false,
        }
    }

    pub fn enabled_collections(&self) -> Vec<&'static str> {
        let mut collections = Vec::new();
        if self.machines {
            collections.push("machines");
        }
        if self.settings {
            collections.push("settings");
        }
        if self.snippets {
            collections.push("snippets");
        }
        if self.notes {
            collections.push("notes");
        }
        if self.proxies {
            collections.push("proxies");
        }
        if self.forwards {
            collections.push("forwards");
        }
        if self.known_hosts {
            collections.push("known_hosts");
        }
        if self.ai {
            collections.push("ai");
        }
        if self.workspace {
            collections.push("workspace");
        }
        if self.credentials {
            collections.push("credentials");
        }
        collections
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncRecord {
    pub collection: String,
    pub id: String,
    pub updated_at_ms: i64,
    pub clock: HybridLogicalClock,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at_ms: Option<i64>,
    #[serde(default)]
    pub data: Map<String, Value>,
    /// Field names whose values remain on this device and never enter a remote payload.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub local_only_fields: BTreeSet<String>,
}

impl SyncRecord {
    pub fn new(
        collection: impl Into<String>,
        id: impl Into<String>,
        updated_at_ms: i64,
        device_id: impl Into<String>,
        data: Map<String, Value>,
    ) -> Self {
        Self {
            collection: collection.into(),
            id: id.into(),
            updated_at_ms,
            clock: HybridLogicalClock::new(updated_at_ms, 0, device_id),
            deleted_at_ms: None,
            data,
            local_only_fields: BTreeSet::new(),
        }
    }

    pub fn with_local_only_fields(
        mut self,
        fields: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.local_only_fields = fields.into_iter().map(Into::into).collect();
        self
    }

    pub fn tombstone(&mut self, deleted_at_ms: i64) {
        self.deleted_at_ms = Some(deleted_at_ms);
        self.updated_at_ms = deleted_at_ms;
        self.clock.wall_ms = deleted_at_ms;
        self.clock.counter = self.clock.counter.saturating_add(1);
        self.data.clear();
    }

    fn is_deleted(&self) -> bool {
        self.deleted_at_ms.is_some()
    }

    fn without_local_only(mut self) -> Self {
        for field in &self.local_only_fields {
            self.data.remove(field);
        }
        self.local_only_fields.clear();
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncDocument {
    pub format: String,
    pub version: u32,
    pub device_id: String,
    pub generated_at_ms: i64,
    #[serde(default)]
    pub scopes: SyncScopes,
    #[serde(default)]
    pub records: Vec<SyncRecord>,
}

impl SyncDocument {
    pub fn new(device_id: impl Into<String>, generated_at_ms: i64, scopes: SyncScopes) -> Self {
        Self {
            format: RECORD_DOCUMENT_FORMAT.to_owned(),
            version: RECORD_DOCUMENT_VERSION,
            device_id: device_id.into(),
            generated_at_ms,
            scopes,
            records: Vec::new(),
        }
    }

    pub fn from_json(input: &[u8]) -> Result<Self, MergeError> {
        let document: Self = serde_json::from_slice(input)
            .map_err(|error| MergeError::InvalidDocument(error.to_string()))?;
        document.validate()?;
        Ok(document)
    }

    pub fn to_json(&self) -> Result<Vec<u8>, MergeError> {
        self.validate()?;
        serde_json::to_vec(self).map_err(|error| MergeError::InvalidDocument(error.to_string()))
    }

    pub fn validate(&self) -> Result<(), MergeError> {
        if self.format != RECORD_DOCUMENT_FORMAT || self.version != RECORD_DOCUMENT_VERSION {
            return Err(MergeError::InvalidDocument(
                "unsupported sync record document".to_owned(),
            ));
        }
        if self.device_id.trim().is_empty() {
            return Err(MergeError::InvalidDocument(
                "sync device id is empty".to_owned(),
            ));
        }
        for record in &self.records {
            if record.collection.trim().is_empty() || record.id.trim().is_empty() {
                return Err(MergeError::InvalidDocument(
                    "sync record requires collection and stable id".to_owned(),
                ));
            }
            if record.clock.device_id.trim().is_empty() {
                return Err(MergeError::InvalidDocument(
                    "sync record clock requires a device id".to_owned(),
                ));
            }
        }
        Ok(())
    }

    /// Returns the exact document shape safe to upload. Local-only field values
    /// are removed from every record and deterministic ordering is applied.
    pub fn remote_view(&self) -> Self {
        let mut remote = self.clone();
        remote.records = self
            .records
            .iter()
            .cloned()
            .map(SyncRecord::without_local_only)
            .collect();
        remote.records.sort_by(|left, right| {
            (&left.collection, &left.id).cmp(&(&right.collection, &right.id))
        });
        remote
    }

    pub fn remote_view_filtered(&self) -> Self {
        let mut remote = self.remote_view();
        remote
            .records
            .retain(|record| remote.scopes.allows(&record.collection));
        remote
    }

    pub fn merge(&self, remote: &SyncDocument, now_ms: i64) -> MergeOutcome {
        let mut merged = self.clone();
        merged.generated_at_ms = now_ms;
        merged.scopes = self.scopes.merge(&remote.scopes);
        let remote = remote.remote_view();
        let mut by_key = merged
            .records
            .drain(..)
            .map(|record| ((record.collection.clone(), record.id.clone()), record))
            .collect::<BTreeMap<_, _>>();
        let mut conflicts = Vec::new();
        for incoming in remote.records {
            let key = (incoming.collection.clone(), incoming.id.clone());
            let Some(local) = by_key.get(&key) else {
                by_key.insert(key, incoming);
                continue;
            };
            let local_remote = local.clone().without_local_only();
            let ordering = compare_records(local, &incoming);
            let concurrent = local.updated_at_ms == incoming.updated_at_ms
                && local.clock != incoming.clock
                && local_remote.data != incoming.data;
            if concurrent {
                conflicts.push(SyncConflict {
                    collection: key.0.clone(),
                    id: key.1.clone(),
                    kept_clock: if ordering == Ordering::Less {
                        incoming.clock.clone()
                    } else {
                        local.clock.clone()
                    },
                    rejected_clock: if ordering == Ordering::Less {
                        local.clock.clone()
                    } else {
                        incoming.clock.clone()
                    },
                });
            }
            if ordering == Ordering::Less {
                let local_only_fields = local.local_only_fields.clone();
                let mut winner = incoming;
                winner.local_only_fields = local_only_fields.clone();
                if !winner.is_deleted() {
                    for field in local_only_fields {
                        if let Some(value) = local.data.get(&field) {
                            winner.data.insert(field, value.clone());
                        }
                    }
                }
                by_key.insert(key, winner);
            }
        }
        merged.records = by_key.into_values().collect();
        let cutoff = now_ms.saturating_sub(TOMBSTONE_RETENTION_MS);
        merged.records.retain(|record| {
            !record.is_deleted() || record.deleted_at_ms.is_some_and(|at| at >= cutoff)
        });
        merged.records.sort_by(|left, right| {
            (&left.collection, &left.id).cmp(&(&right.collection, &right.id))
        });
        MergeOutcome { merged, conflicts }
    }
}

fn compare_records(left: &SyncRecord, right: &SyncRecord) -> Ordering {
    left.clock
        .cmp(&right.clock)
        .then_with(|| left.updated_at_ms.cmp(&right.updated_at_ms))
        .then_with(|| canonical_json(&left.data).cmp(&canonical_json(&right.data)))
}

fn canonical_json(value: &Map<String, Value>) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncConflict {
    pub collection: String,
    pub id: String,
    pub kept_clock: HybridLogicalClock,
    pub rejected_clock: HybridLogicalClock,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MergeOutcome {
    pub merged: SyncDocument,
    pub conflicts: Vec<SyncConflict>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeError {
    InvalidDocument(String),
    InvalidPayload(String),
    Envelope(EnvelopeError),
}

impl std::fmt::Display for MergeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidDocument(message) => write!(formatter, "invalid sync document: {message}"),
            Self::InvalidPayload(message) => write!(formatter, "invalid sync payload: {message}"),
            Self::Envelope(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for MergeError {}

impl From<EnvelopeError> for MergeError {
    fn from(error: EnvelopeError) -> Self {
        Self::Envelope(error)
    }
}

/// Encrypts a document using the existing OrbitDesk sync envelope format.
pub fn encrypt_sync_document(
    document: &SyncDocument,
    passphrase: &str,
) -> Result<SyncEnvelope, MergeError> {
    let remote = document.remote_view_filtered();
    remote.validate()?;
    let payload = serde_json::json!({
        "format": SYNC_PAYLOAD_FORMAT,
        "version": SYNC_PAYLOAD_VERSION,
        "generatedAt": remote.generated_at_ms,
        "scopes": remote.scopes,
        "data": {
            "document": remote
        }
    });
    encrypt_sync_payload(&payload, passphrase).map_err(MergeError::Envelope)
}

/// Decrypts a sync envelope and accepts both the new record document and the
/// legacy `{"format","version","data":{"machines":[]}}` payload shape.
pub fn decrypt_sync_document(
    envelope: &SyncEnvelope,
    passphrase: &str,
) -> Result<SyncDocument, MergeError> {
    let payload = decrypt_sync_payload(envelope, passphrase)?;
    let data = payload
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| MergeError::InvalidPayload("missing data object".to_owned()))?;
    if let Some(document) = data.get("document") {
        let document: SyncDocument = serde_json::from_value(document.clone())
            .map_err(|error| MergeError::InvalidDocument(error.to_string()))?;
        document.validate()?;
        return Ok(document);
    }
    legacy_payload_to_document(&payload)
}

fn legacy_payload_to_document(payload: &Value) -> Result<SyncDocument, MergeError> {
    let generated = payload
        .get("generatedAt")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let mut document = SyncDocument::new(
        "legacy",
        generated,
        serde_json::from_value(payload.get("scopes").cloned().unwrap_or(Value::Null))
            .unwrap_or_default(),
    );
    let data = payload
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| MergeError::InvalidPayload("missing data object".to_owned()))?;
    for (collection, value) in data {
        match value {
            Value::Array(items) => {
                for (index, item) in items.iter().enumerate() {
                    let Some(object) = item.as_object() else {
                        continue;
                    };
                    let id = object
                        .get("id")
                        .and_then(stable_id)
                        .or_else(|| object.get("syncId").and_then(stable_id))
                        .unwrap_or_else(|| format!("{collection}-{index}"));
                    let updated = object
                        .get("updated_at")
                        .or_else(|| object.get("updatedAt"))
                        .and_then(Value::as_i64)
                        .unwrap_or(generated);
                    document.records.push(SyncRecord::new(
                        collection.clone(),
                        id,
                        updated,
                        "legacy",
                        object.clone(),
                    ));
                }
            }
            Value::Object(object) => {
                for (id, item) in object {
                    let mut data = item.as_object().cloned().unwrap_or_default();
                    if data.is_empty() {
                        data.insert("value".to_owned(), item.clone());
                    }
                    document.records.push(SyncRecord::new(
                        collection.clone(),
                        id.clone(),
                        generated,
                        "legacy",
                        data,
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(document)
}

fn stable_id(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| value.as_u64().map(|value| value.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record(id: &str, updated: i64, device: &str, name: &str) -> SyncRecord {
        let data = Map::from_iter([
            ("id".to_owned(), json!(id)),
            ("name".to_owned(), json!(name)),
            ("windowBounds".to_owned(), json!({"x": 1})),
        ]);
        SyncRecord::new("machines", id, updated, device, data)
            .with_local_only_fields(["windowBounds"])
    }

    #[test]
    fn merge_is_deterministic_and_preserves_local_only_fields() {
        let now = 1_800_000_000_000;
        let mut local = SyncDocument::new("laptop", now, SyncScopes::safe_default());
        local.records.push(record("m1", 100, "laptop", "Local"));
        let mut remote = SyncDocument::new("desktop", now, SyncScopes::safe_default());
        remote.records.push(record("m1", 200, "desktop", "Remote"));

        let outcome = local.merge(&remote, now);
        let winner = &outcome.merged.records[0];
        assert_eq!(winner.data["name"], "Remote");
        assert_eq!(winner.data["windowBounds"], json!({"x": 1}));
        let remote_json = outcome.merged.remote_view().to_json().expect("json");
        let remote_text = String::from_utf8(remote_json).expect("utf8");
        assert!(!remote_text.contains("windowBounds"));
        assert!(outcome.conflicts.is_empty());
    }

    #[test]
    fn tombstone_wins_then_expires_after_ninety_days() {
        let now = 1_800_000_000_000;
        let mut local = SyncDocument::new("laptop", now, SyncScopes::safe_default());
        local.records.push(record("m1", 100, "laptop", "Local"));
        let mut remote = SyncDocument::new("desktop", now, SyncScopes::safe_default());
        let mut deleted = record("m1", 200, "desktop", "Remote");
        deleted.tombstone(now);
        remote.records.push(deleted);

        let merged = local.merge(&remote, now).merged;
        assert!(merged.records[0].deleted_at_ms.is_some());
        assert!(merged.records[0].data.is_empty());

        let expired = merged.merge(
            &SyncDocument::new("other", now, SyncScopes::safe_default()),
            now + TOMBSTONE_RETENTION_MS + 1,
        );
        assert!(expired.merged.records.is_empty());
    }

    #[test]
    fn same_timestamp_concurrent_writes_are_totally_ordered_and_reported() {
        let now = 1_800_000_000_000;
        let mut left = SyncDocument::new("a-device", now, SyncScopes::safe_default());
        let mut right = SyncDocument::new("b-device", now, SyncScopes::safe_default());
        left.records.push(record("m1", now, "a-device", "A"));
        right.records.push(record("m1", now, "b-device", "B"));

        let first = left.merge(&right, now);
        let second = right.merge(&left, now);
        assert_eq!(first.conflicts.len(), 1);
        assert_eq!(second.conflicts.len(), 1);
        assert_eq!(first.merged.records[0].data["name"], "B");
        assert_eq!(second.merged.records[0].data["name"], "B");
    }

    #[test]
    fn encrypted_document_roundtrips_and_strips_local_fields() {
        let now = 1_800_000_000_000;
        let mut document = SyncDocument::new("laptop", now, SyncScopes::safe_default());
        document.records.push(record("m1", now, "laptop", "Node"));
        let envelope = encrypt_sync_document(&document, "sync-pass-123").expect("encrypt");
        assert!(!envelope.payload.contains("windowBounds"));
        let decoded = decrypt_sync_document(&envelope, "sync-pass-123").expect("decrypt");
        assert_eq!(decoded.records[0].data["name"], "Node");
        assert!(!decoded.records[0].data.contains_key("windowBounds"));
        assert!(matches!(
            decrypt_sync_document(&envelope, "wrong-pass-123"),
            Err(MergeError::Envelope(_))
        ));
    }

    #[test]
    fn legacy_payload_is_converted_to_stable_records() {
        let payload = json!({
            "format": SYNC_PAYLOAD_FORMAT,
            "version": SYNC_PAYLOAD_VERSION,
            "generatedAt": 1234,
            "scopes": {"machines": true},
            "data": {
                "machines": [{"id": "m1", "name": "Node"}],
                "settings": {"theme": "dark"}
            }
        });
        let document = legacy_payload_to_document(&payload).expect("legacy");
        assert_eq!(document.records.len(), 2);
        assert!(
            document
                .records
                .iter()
                .any(|record| { record.collection == "machines" && record.id == "m1" })
        );
        assert!(
            document
                .records
                .iter()
                .any(|record| { record.collection == "settings" && record.id == "theme" })
        );
    }

    #[test]
    fn clock_tick_advances_above_both_local_and_remote() {
        let local = HybridLogicalClock::new(100, 4, "a");
        let remote = HybridLogicalClock::new(120, 2, "b");
        assert_eq!(
            tick_clock(Some(&local), Some(&remote), 90, "a").key(),
            (120, 3, "a")
        );
        assert_eq!(
            tick_clock(Some(&local), Some(&local), 120, "a").key(),
            (120, 0, "a")
        );
        assert_eq!(
            tick_clock(Some(&local), Some(&remote), 130, "a").key(),
            (130, 0, "a")
        );
    }

    #[test]
    fn remote_export_applies_scope_whitelist_and_credentials_default_off() {
        let now = 1_800_000_000_000;
        let mut scopes = SyncScopes::safe_default();
        scopes.notes = false;
        let mut document = SyncDocument::new("laptop", now, scopes);
        document.records.push(record("m1", now, "laptop", "Node"));
        document.records.push(SyncRecord::new(
            "notes",
            "n1",
            now,
            "laptop",
            Map::from_iter([("body".to_owned(), json!("private note"))]),
        ));
        document.records.push(SyncRecord::new(
            "credentials",
            "c1",
            now,
            "laptop",
            Map::from_iter([("secret".to_owned(), json!("not uploaded"))]),
        ));
        let envelope = encrypt_sync_document(&document, "sync-pass-123").expect("encrypt");
        let payload = decrypt_sync_payload(&envelope, "sync-pass-123").expect("payload");
        let records = payload["data"]["document"]["records"]
            .as_array()
            .expect("records");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["collection"], "machines");
        assert!(!document.scopes.credentials);
        assert_eq!(
            SyncScopes::safe_default().enabled_collections(),
            vec![
                "machines",
                "settings",
                "snippets",
                "notes",
                "proxies",
                "forwards",
                "known_hosts",
                "ai",
                "workspace"
            ]
        );
    }
}
