pub mod backup;
mod envelope;
mod native_backup;
pub mod sync;

pub use backup::{
    BACKUP_FORMAT, BACKUP_VERSION, BackupEnvelope, BackupMetadata, DecryptedBackup,
    MAX_BACKUP_BYTES, MAX_PAYLOAD_BYTES, PAYLOAD_FORMAT, PAYLOAD_VERSION, decrypt_backup_files,
    encrypt_backup_files,
};
pub use envelope::EnvelopeError;
pub use native_backup::{
    MAX_NATIVE_DATABASE_BYTES, MAX_NATIVE_KNOWN_HOSTS_BYTES, NATIVE_BACKUP_FORMAT,
    NATIVE_BACKUP_VERSION, NATIVE_PAYLOAD_FORMAT, NATIVE_PAYLOAD_VERSION, NativeBackupData,
    decrypt_native_backup, encrypt_native_backup,
};
pub use sync::{
    ENVELOPE_FORMAT, ENVELOPE_VERSION, MAX_SYNC_FILE_BYTES, SYNC_PAYLOAD_FORMAT,
    SYNC_PAYLOAD_VERSION, SyncEnvelope, decrypt_sync_payload, encrypt_sync_payload,
};
