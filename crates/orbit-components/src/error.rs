use std::io::ErrorKind;

use thiserror::Error;

use crate::path::PathViolation;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ComponentError {
    #[error("manifest JSON is invalid")]
    InvalidManifestJson,
    #[error("unsupported manifest schema version")]
    UnsupportedManifestSchema,
    #[error("component identifier is invalid")]
    InvalidComponentId,
    #[error("component name is invalid")]
    InvalidComponentName,
    #[error("component entry path is invalid")]
    InvalidEntry,
    #[error("component description is invalid")]
    InvalidDescription,
    #[error("semantic version is invalid")]
    InvalidVersion,
    #[error("semantic version is too long")]
    VersionTooLong,
    #[error("manifest contains too many files")]
    TooManyFiles,
    #[error("manifest is too large")]
    ManifestTooLarge,
    #[error("manifest contains a duplicate file path")]
    DuplicateManifestPath,
    #[error("manifest uses a reserved package path")]
    ReservedManifestPath,
    #[error("component file is too large")]
    SingleFileTooLarge,
    #[error("component files exceed the total size limit")]
    TotalSizeTooLarge,
    #[error("manifest file hash is invalid")]
    InvalidFileHash,
    #[error("unsafe relative path: {0}")]
    UnsafePath(PathViolation),
    #[error("trust store JSON is invalid")]
    InvalidTrustJson,
    #[error("unsupported trust store schema version")]
    UnsupportedTrustSchema,
    #[error("signature envelope JSON is invalid")]
    InvalidSignatureJson,
    #[error("unsupported signature envelope schema version")]
    UnsupportedSignatureSchema,
    #[error("key identifier is invalid")]
    InvalidKeyId,
    #[error("base64 encoding is invalid")]
    InvalidBase64,
    #[error("hex encoding is invalid")]
    InvalidHex,
    #[error("public key length is invalid")]
    InvalidPublicKeyLength,
    #[error("public key is invalid")]
    InvalidPublicKey,
    #[error("signature length is invalid")]
    InvalidSignatureLength,
    #[error("signature verification failed")]
    InvalidSignature,
    #[error("duplicate trusted key")]
    DuplicateKey,
    #[error("duplicate revocation entry")]
    DuplicateRevocation,
    #[error("signing key is not trusted")]
    UnknownKey,
    #[error("signature envelope is marked revoked")]
    SignatureRevoked,
    #[error("signing key is revoked")]
    KeyRevoked,
    #[error("signature is not yet valid")]
    SignatureNotYetValid,
    #[error("signature has expired")]
    SignatureExpired,
    #[error("signature validity window is invalid")]
    InvalidValidityWindow,
    #[error("package signature is required")]
    MissingSignature,
    #[error("trusted key store is required to verify the signature")]
    TrustStoreRequired,
    #[error("package exceeds the input size limit")]
    PackageTooLarge,
    #[error("ZIP archive is invalid")]
    InvalidZip,
    #[error("ZIP archive is truncated")]
    ZipTruncated,
    #[error("ZIP64 archives are not supported")]
    Zip64Unsupported,
    #[error("multi-disk ZIP archives are not supported")]
    MultiDiskUnsupported,
    #[error("ZIP central directory exceeds the size limit")]
    CentralDirectoryTooLarge,
    #[error("ZIP archive contains too many entries")]
    TooManyEntries,
    #[error("ZIP compression method is not supported")]
    UnsupportedCompression,
    #[error("encrypted ZIP entries are not supported")]
    EncryptedEntry,
    #[error("ZIP entry flags are not supported")]
    UnsupportedZipFlags,
    #[error("ZIP filename encoding is invalid")]
    InvalidFilenameEncoding,
    #[error("ZIP directory entries are not allowed")]
    DirectoryEntry,
    #[error("ZIP symlink or special-file entries are not allowed")]
    SpecialFileEntry,
    #[error("ZIP archive contains a duplicate entry")]
    DuplicateArchiveEntry,
    #[error("ZIP central directory does not match its declared size")]
    CentralDirectoryMismatch,
    #[error("ZIP local header does not match the central directory")]
    LocalHeaderMismatch,
    #[error("ZIP entries are not contiguous")]
    NonContiguousArchive,
    #[error("ZIP entry data is truncated")]
    MissingPayloadData,
    #[error("ZIP entry CRC32 does not match")]
    CrcMismatch,
    #[error("ZIP entry size does not match")]
    SizeMismatch,
    #[error("ZIP entry exceeds the compression ratio limit")]
    CompressionRatioExceeded,
    #[error("ZIP entry exceeds the decompression limit")]
    DecompressionLimitExceeded,
    #[error("ZIP deflate stream is invalid")]
    InvalidCompressionStream,
    #[error("ZIP data descriptor is invalid")]
    DataDescriptorInvalid,
    #[error("package does not contain manifest.json")]
    MissingManifest,
    #[error("package does not contain a declared payload file")]
    MissingPayloadFile,
    #[error("package contains an undeclared payload entry")]
    UnexpectedArchiveEntry,
    #[error("payload file content does not match its manifest hash")]
    FileHashMismatch,
    #[error("payload file size does not match its manifest entry")]
    FileSizeMismatch,
    #[error("component store is locked by another operation")]
    LockBusy,
    #[error("filesystem operation failed: {0:?}")]
    Io(ErrorKind),
    #[error("component store path is unsafe")]
    UnsafeStorePath,
    #[error("component metadata is invalid")]
    InvalidComponentState,
    #[error("unsupported component state schema version")]
    UnsupportedStateSchema,
    #[error("component is not installed")]
    ComponentNotFound,
    #[error("component version is already installed")]
    VersionAlreadyInstalled,
    #[error("component downgrade requires explicit force")]
    DowngradeNotAllowed,
    #[error("component requires a newer application version")]
    IncompatibleAppVersion,
    #[error("component has no previous version to roll back to")]
    RollbackUnavailable,
    #[error("installed component contains an undeclared file")]
    UnexpectedInstalledFile,
    #[error("installed component is missing a declared file")]
    MissingInstalledFile,
    #[error("JSON serialization failed")]
    SerializationFailed,
}

impl ComponentError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidManifestJson => "MANIFEST_INVALID_JSON",
            Self::UnsupportedManifestSchema => "MANIFEST_UNSUPPORTED_SCHEMA",
            Self::InvalidComponentId => "MANIFEST_INVALID_ID",
            Self::InvalidComponentName => "MANIFEST_INVALID_NAME",
            Self::InvalidEntry => "MANIFEST_INVALID_ENTRY",
            Self::InvalidDescription => "MANIFEST_INVALID_DESCRIPTION",
            Self::InvalidVersion => "MANIFEST_INVALID_VERSION",
            Self::VersionTooLong => "MANIFEST_VERSION_TOO_LONG",
            Self::TooManyFiles => "MANIFEST_TOO_MANY_FILES",
            Self::ManifestTooLarge => "MANIFEST_TOO_LARGE",
            Self::DuplicateManifestPath => "MANIFEST_DUPLICATE_PATH",
            Self::ReservedManifestPath => "MANIFEST_RESERVED_PATH",
            Self::SingleFileTooLarge => "MANIFEST_FILE_TOO_LARGE",
            Self::TotalSizeTooLarge => "MANIFEST_TOTAL_SIZE_TOO_LARGE",
            Self::InvalidFileHash => "MANIFEST_INVALID_HASH",
            Self::UnsafePath(_) => "PATH_UNSAFE",
            Self::InvalidTrustJson => "TRUST_INVALID_JSON",
            Self::UnsupportedTrustSchema => "TRUST_UNSUPPORTED_SCHEMA",
            Self::InvalidSignatureJson => "SIGNATURE_INVALID_JSON",
            Self::UnsupportedSignatureSchema => "SIGNATURE_UNSUPPORTED_SCHEMA",
            Self::InvalidKeyId => "TRUST_INVALID_KEY_ID",
            Self::InvalidBase64 => "ENCODING_INVALID_BASE64",
            Self::InvalidHex => "ENCODING_INVALID_HEX",
            Self::InvalidPublicKeyLength => "TRUST_INVALID_PUBLIC_KEY_LENGTH",
            Self::InvalidPublicKey => "TRUST_INVALID_PUBLIC_KEY",
            Self::InvalidSignatureLength => "SIGNATURE_INVALID_LENGTH",
            Self::InvalidSignature => "SIGNATURE_INVALID",
            Self::DuplicateKey => "TRUST_DUPLICATE_KEY",
            Self::DuplicateRevocation => "TRUST_DUPLICATE_REVOCATION",
            Self::UnknownKey => "SIGNATURE_UNKNOWN_KEY",
            Self::SignatureRevoked => "SIGNATURE_REVOKED",
            Self::KeyRevoked => "TRUST_KEY_REVOKED",
            Self::SignatureNotYetValid => "SIGNATURE_NOT_YET_VALID",
            Self::SignatureExpired => "SIGNATURE_EXPIRED",
            Self::InvalidValidityWindow => "SIGNATURE_INVALID_VALIDITY",
            Self::MissingSignature => "SIGNATURE_MISSING",
            Self::TrustStoreRequired => "TRUST_STORE_REQUIRED",
            Self::PackageTooLarge => "ZIP_PACKAGE_TOO_LARGE",
            Self::InvalidZip => "ZIP_INVALID",
            Self::ZipTruncated => "ZIP_TRUNCATED",
            Self::Zip64Unsupported => "ZIP64_UNSUPPORTED",
            Self::MultiDiskUnsupported => "ZIP_MULTI_DISK_UNSUPPORTED",
            Self::CentralDirectoryTooLarge => "ZIP_CENTRAL_DIRECTORY_TOO_LARGE",
            Self::TooManyEntries => "ZIP_TOO_MANY_ENTRIES",
            Self::UnsupportedCompression => "ZIP_UNSUPPORTED_COMPRESSION",
            Self::EncryptedEntry => "ZIP_ENCRYPTED_ENTRY",
            Self::UnsupportedZipFlags => "ZIP_UNSUPPORTED_FLAGS",
            Self::InvalidFilenameEncoding => "ZIP_INVALID_FILENAME_ENCODING",
            Self::DirectoryEntry => "ZIP_DIRECTORY_ENTRY",
            Self::SpecialFileEntry => "ZIP_SPECIAL_FILE_ENTRY",
            Self::DuplicateArchiveEntry => "ZIP_DUPLICATE_ENTRY",
            Self::CentralDirectoryMismatch => "ZIP_CENTRAL_DIRECTORY_MISMATCH",
            Self::LocalHeaderMismatch => "ZIP_LOCAL_HEADER_MISMATCH",
            Self::NonContiguousArchive => "ZIP_NON_CONTIGUOUS",
            Self::MissingPayloadData => "ZIP_DATA_TRUNCATED",
            Self::CrcMismatch => "ZIP_CRC_MISMATCH",
            Self::SizeMismatch => "ZIP_SIZE_MISMATCH",
            Self::CompressionRatioExceeded => "ZIP_COMPRESSION_RATIO_EXCEEDED",
            Self::DecompressionLimitExceeded => "ZIP_DECOMPRESSION_LIMIT_EXCEEDED",
            Self::InvalidCompressionStream => "ZIP_INVALID_DEFLATE_STREAM",
            Self::DataDescriptorInvalid => "ZIP_DATA_DESCRIPTOR_INVALID",
            Self::MissingManifest => "PACKAGE_MISSING_MANIFEST",
            Self::MissingPayloadFile => "PACKAGE_MISSING_FILE",
            Self::UnexpectedArchiveEntry => "PACKAGE_UNDECLARED_ENTRY",
            Self::FileHashMismatch => "PACKAGE_FILE_HASH_MISMATCH",
            Self::FileSizeMismatch => "PACKAGE_FILE_SIZE_MISMATCH",
            Self::LockBusy => "STORE_LOCK_BUSY",
            Self::Io(_) => "STORE_IO_ERROR",
            Self::UnsafeStorePath => "STORE_UNSAFE_PATH",
            Self::InvalidComponentState => "STORE_INVALID_STATE",
            Self::UnsupportedStateSchema => "STORE_UNSUPPORTED_SCHEMA",
            Self::ComponentNotFound => "STORE_COMPONENT_NOT_FOUND",
            Self::VersionAlreadyInstalled => "STORE_VERSION_ALREADY_INSTALLED",
            Self::DowngradeNotAllowed => "STORE_DOWNGRADE_NOT_ALLOWED",
            Self::IncompatibleAppVersion => "STORE_INCOMPATIBLE_APP_VERSION",
            Self::RollbackUnavailable => "STORE_ROLLBACK_UNAVAILABLE",
            Self::UnexpectedInstalledFile => "STORE_UNDECLARED_FILE",
            Self::MissingInstalledFile => "STORE_MISSING_FILE",
            Self::SerializationFailed => "SERIALIZATION_FAILED",
        }
    }
}

impl From<std::io::Error> for ComponentError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.kind())
    }
}
