use std::path::PathBuf;
use thiserror::Error;

/// Unified error type for `piulink-settings`.
#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("JSON serialization/deserialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("unsupported schemaVersion {found} (expected {expected})")]
    UnsupportedSchemaVersion { found: u32, expected: u32 },

    #[error("revision conflict (CAS failed): expected revision {expected}, but current on-disk revision is {actual}")]
    RevisionConflict { expected: u64, actual: u64 },

    #[error("settings validation failed: {0}")]
    Validation(String),

    #[error("controlled host '{0}' not found in client.hosts")]
    HostNotFound(String),

    #[error("client namespace is absent in settings document")]
    MissingClientNamespace,

    #[error("host namespace is absent in settings document")]
    MissingHostNamespace,

    #[error("privilege boundary violation: client path ({client}) and host path ({host}) must be distinct")]
    PrivilegeBoundaryViolation { client: PathBuf, host: PathBuf },
}

pub type Result<T> = std::result::Result<T, SettingsError>;
