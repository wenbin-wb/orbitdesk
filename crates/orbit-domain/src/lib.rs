pub mod error;
pub mod host_catalog;
pub mod machine;
pub mod network;
pub mod note;
pub mod secret;
pub mod trash;
pub mod workspace;

pub use error::{ErrorCode, OrbitError};
pub use host_catalog::{
    HostCatalogDocument, HostCatalogEntry, HostCatalogExportFormat, export_catalog,
    export_catalog_csv, export_catalog_json, export_openssh_config, import_catalog,
    import_catalog_csv, import_catalog_json, import_openssh_config,
};
pub use machine::{
    AuthMethod, ConnectionChange, Credentials, HostKeyState, Machine, MachineId, MachineInput,
    MachineProtocol, MachineStatus, MachineStatusReport, PublicMachine, SshOutboundProxyMode,
    normalize_server_alive_count_max, normalize_server_alive_interval, normalize_tags,
    normalize_totp_secret,
};
pub use network::{ProxyJump, normalize_host, normalize_port, normalize_user};
pub use note::{
    Note, NoteFolder, NoteFolderId, NoteId, NoteInput, NoteQuery, NoteSort, NoteUpdate,
    markdown_summary, markdown_title,
};
pub use secret::SecretString;
pub use trash::{
    TrashBatchAction, TrashBatchAddRequest, TrashBatchDeleteRequest, TrashBatchErrorCode,
    TrashBatchFailure, TrashBatchRestoreRequest, TrashBatchResult, TrashBatchSuccess,
    TrashDeletePolicy, TrashEntry, TrashId, TrashKind, TrashPolicy, TrashQuery,
    TrashRestoreConflict, TrashRestorePolicy, TrashSort, TrashSourceFilter,
    normalize_trash_original_path, normalize_trash_relative_path,
    validate_trash_restore_destination,
};
pub use workspace::{WorkspaceLock, WorkspaceSettings};
