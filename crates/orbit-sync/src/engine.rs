use crate::merge::{
    MergeError, SyncConflict, SyncDocument, decrypt_sync_document, encrypt_sync_document,
};
use crate::remote::{PushCondition, RemoteSyncError, SyncProvider};
use crate::sync::SyncEnvelope;

const MAX_PUSH_ATTEMPTS: u8 = 3;

#[derive(Debug, Clone, PartialEq)]
pub struct SyncRunOutcome {
    pub document: SyncDocument,
    pub conflicts: Vec<SyncConflict>,
    pub pushed: bool,
    pub attempts: u8,
    pub etag: Option<String>,
    pub remote_id: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SyncRunError {
    #[error("remote sync failed: {0}")]
    Remote(#[from] RemoteSyncError),
    #[error("sync data is invalid: {0}")]
    Merge(#[from] MergeError),
    #[error("sync envelope is invalid: {0}")]
    Envelope(String),
}

pub async fn sync_once(
    provider: &dyn SyncProvider,
    local: &SyncDocument,
    passphrase: &str,
    now_ms: i64,
) -> Result<SyncRunOutcome, SyncRunError> {
    let mut conflicts = Vec::new();
    let mut attempt = 0_u8;
    while attempt < MAX_PUSH_ATTEMPTS {
        attempt += 1;
        let remote_object = provider.pull().await?;
        let remote_document = match remote_object.as_ref() {
            Some(object) => {
                let envelope: SyncEnvelope =
                    serde_json::from_slice(&object.bytes).map_err(|error| {
                        SyncRunError::Envelope(format!("invalid remote envelope: {error}"))
                    })?;
                Some(decrypt_sync_document(&envelope, passphrase)?)
            }
            None => None,
        };
        let merged = match remote_document.as_ref() {
            Some(remote) => {
                let outcome = local.merge(remote, now_ms);
                conflicts = outcome.conflicts;
                outcome.merged
            }
            None => {
                let mut document = local.clone();
                document.generated_at_ms = now_ms;
                document.validate()?;
                document
            }
        };
        let needs_push = remote_document.as_ref().is_none_or(|remote| {
            let left = merged.remote_view_filtered();
            let right = remote.remote_view_filtered();
            left.scopes != right.scopes || left.records != right.records
        });
        if !needs_push {
            return Ok(SyncRunOutcome {
                document: merged,
                conflicts,
                pushed: false,
                attempts: attempt,
                etag: remote_object
                    .as_ref()
                    .and_then(|object| object.etag.clone()),
                remote_id: remote_object.and_then(|object| object.remote_id),
            });
        }
        let condition = match remote_object.as_ref() {
            Some(object) => object
                .etag
                .clone()
                .map(PushCondition::IfMatch)
                .unwrap_or(PushCondition::Any),
            None => PushCondition::IfNoneMatchStar,
        };
        let envelope = encrypt_sync_document(&merged, passphrase)?;
        let bytes = serde_json::to_vec(&envelope)
            .map_err(|error| SyncRunError::Envelope(error.to_string()))?;
        match provider.push(&bytes, condition).await {
            Ok(outcome) => {
                return Ok(SyncRunOutcome {
                    document: merged,
                    conflicts,
                    pushed: true,
                    attempts: attempt,
                    etag: outcome.etag,
                    remote_id: outcome
                        .remote_id
                        .or_else(|| remote_object.and_then(|object| object.remote_id)),
                });
            }
            Err(RemoteSyncError::Conflict) if attempt < MAX_PUSH_ATTEMPTS => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(RemoteSyncError::Conflict.into())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use serde_json::Map;

    use super::*;
    use crate::merge::SyncScopes;
    use crate::remote::{PushOutcome, RemoteSyncObject};

    #[derive(Default)]
    struct FakeProvider {
        state: Mutex<FakeState>,
    }

    #[derive(Default)]
    struct FakeState {
        object: Option<RemoteSyncObject>,
        push_count: usize,
        conflicts_remaining: u8,
        writes: Vec<Vec<u8>>,
    }

    #[async_trait]
    impl SyncProvider for FakeProvider {
        fn label(&self) -> &str {
            "fake"
        }

        async fn test_connection(&self) -> Result<(), RemoteSyncError> {
            Ok(())
        }

        async fn pull(&self) -> Result<Option<RemoteSyncObject>, RemoteSyncError> {
            Ok(self.state.lock().expect("state").object.clone())
        }

        async fn push(
            &self,
            bytes: &[u8],
            condition: PushCondition,
        ) -> Result<PushOutcome, RemoteSyncError> {
            let mut state = self.state.lock().expect("state");
            if state.conflicts_remaining > 0 {
                state.conflicts_remaining -= 1;
                return Err(RemoteSyncError::Conflict);
            }
            if matches!(condition, PushCondition::IfNoneMatchStar) && state.object.is_some() {
                return Err(RemoteSyncError::Conflict);
            }
            state.push_count += 1;
            state.writes.push(bytes.to_vec());
            state.object = Some(RemoteSyncObject {
                bytes: bytes.to_vec(),
                etag: Some(format!("\"etag-{}\"", state.push_count)),
                remote_id: Some("remote-1".to_owned()),
            });
            Ok(PushOutcome {
                etag: Some(format!("\"etag-{}\"", state.push_count)),
                remote_id: Some("remote-1".to_owned()),
            })
        }
    }

    fn record(name: &str, value: &str) -> Map<String, serde_json::Value> {
        serde_json::json!({"name": name, "value": value})
            .as_object()
            .expect("object")
            .clone()
    }

    #[tokio::test]
    async fn sync_pull_merge_push_retries_conflict_and_then_skips_unchanged() {
        let provider = FakeProvider::default();
        provider.state.lock().expect("state").conflicts_remaining = 1;
        let scopes = SyncScopes::safe_default();
        let mut local = SyncDocument::new("device-a", 100, scopes.clone());
        local.records.push(crate::merge::SyncRecord::new(
            "machines",
            "host-1",
            100,
            "device-a",
            record("local", "new"),
        ));

        let first = sync_once(&provider, &local, "sync-pass-123", 200)
            .await
            .expect("first sync");
        assert!(first.pushed);
        assert_eq!(first.attempts, 2);
        assert_eq!(first.remote_id.as_deref(), Some("remote-1"));
        assert_eq!(provider.state.lock().expect("state").push_count, 1);

        let second = sync_once(&provider, &first.document, "sync-pass-123", 300)
            .await
            .expect("second sync");
        assert!(!second.pushed);
        assert_eq!(second.attempts, 1);
        assert_eq!(provider.state.lock().expect("state").push_count, 1);
    }
}
