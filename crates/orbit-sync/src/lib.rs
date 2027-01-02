pub mod backup;
pub mod backup_catalog;
pub mod engine;
mod envelope;
mod git;
pub mod merge;
mod native_backup;
pub mod remote;
pub mod s3;
pub mod sync;

pub use backup::{
    BACKUP_FORMAT, BACKUP_VERSION, BackupEnvelope, BackupMetadata, DecryptedBackup,
    MAX_BACKUP_BYTES, MAX_PAYLOAD_BYTES, PAYLOAD_FORMAT, PAYLOAD_VERSION, decrypt_backup_files,
    encrypt_backup_files,
};
pub use backup_catalog::{
    BackupCatalogError, BackupPruneReport, BackupRetentionPolicy, ManagedBackupFile,
    ManagedBackupValidation, current_time_ms, list_managed_backups, plan_backup_retention,
    prune_managed_backups, suggested_backup_name, validate_managed_backup_file,
};
pub use engine::{SyncRunError, SyncRunOutcome, sync_once};
pub use envelope::EnvelopeError;
pub use git::{
    CnbClient, CnbConfig, DEFAULT_GIT_BRANCH, GitLabClient, GitLabConfig, GiteaClient, GiteaConfig,
    GiteeClient, GiteeConfig,
};
pub use merge::{
    HybridLogicalClock, MergeError, MergeOutcome, RECORD_DOCUMENT_FORMAT, RECORD_DOCUMENT_VERSION,
    SyncConflict, SyncDocument, SyncRecord, SyncScopes, TOMBSTONE_RETENTION_MS,
    decrypt_sync_document, encrypt_sync_document, tick_clock,
};
pub use native_backup::{
    MAX_NATIVE_DATABASE_BYTES, MAX_NATIVE_KNOWN_HOSTS_BYTES, NATIVE_BACKUP_FORMAT,
    NATIVE_BACKUP_VERSION, NATIVE_PAYLOAD_FORMAT, NATIVE_PAYLOAD_VERSION, NativeBackupData,
    NativeBackupInspection, decrypt_native_backup, encrypt_native_backup, validate_native_backup,
};
pub use remote::{
    GitHubGistClient, GitHubGistConfig, PushCondition, PushOutcome, RemoteSyncError,
    RemoteSyncObject, SyncProvider, WebDavClient, WebDavConfig,
};
pub use s3::{S3Client, S3Config};
pub use sync::{
    ENVELOPE_FORMAT, ENVELOPE_VERSION, MAX_SYNC_FILE_BYTES, SYNC_PAYLOAD_FORMAT,
    SYNC_PAYLOAD_VERSION, SyncEnvelope, decrypt_sync_payload, encrypt_sync_payload,
};
