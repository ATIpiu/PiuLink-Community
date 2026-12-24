//! `piulink-settings`: Unified cross-platform v2 settings schema, 6-tier isolation model,
//! sparse inheritance merge engine, 5-step crash-safe atomic store, Suite privilege boundary
//! path helpers, and legacy v1 config migration.

pub mod error;
pub mod merge;
pub mod migrate;
pub mod paths;
pub mod schema;
pub mod store;

pub use error::{Result, SettingsError};
pub use merge::{
    apply_profile_layer, resolve_effective_profile, resolve_for_host, EffectiveAudioProfile,
    EffectiveBoundPresetsProfile, EffectiveCollaborationAndLifecycleProfile,
    EffectiveGyroAssistSettings, EffectiveHostDisplayAndSessionProfile,
    EffectiveHostStreamProfile, EffectiveInputProfile, EffectiveSdrToHdrSettings,
    EffectiveSshProfile, EffectiveUpscaleSettings, EffectiveVideoProfile, EffectiveWanOverride,
    NetworkRouteKind,
};
pub use migrate::{
    archive_migrated_file, migrate_legacy_default_stream_settings_json, migrate_legacy_files,
    migrate_legacy_host_prefs_json, migrate_legacy_hosts_json,
    migrate_legacy_linux_stream_prefs_json, migrate_legacy_ui_prefs_json, ExtractedSecret,
    ExtractedSecretKind, LegacyConfigSources, MigrationReport,
};
pub use paths::{
    default_client_settings_path, default_service_host_settings_path,
    ensure_distinct_privilege_boundary, PrivilegeScope, SettingsFilePaths, SuitePrivilegePaths,
    CLIENT_SETTINGS_FILENAME, HOST_SETTINGS_FILENAME,
};
pub use schema::*;
pub use store::{LoadStatus, SettingsStore};
