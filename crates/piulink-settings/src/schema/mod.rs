//! Strongly-typed Rust models for the PiuLink Unified Settings Schema v2.
//!
//! Covers all six isolation tiers:
//! - `G-Client`: [`ClientGlobalSettings`] (`client.global`)
//! - `H-Profile`: [`HostStreamProfile`] (`client.defaults` + `client.hosts[i].settings`)
//! - `T-Preset`: [`ClientPresetPools`] (`client.presets`)
//! - `G-Host`: [`HostGlobalSettings`] + `host.apps` (`host.global`, `host.apps`)
//! - `C-Policy`: [`ClientPolicyEntry`] (`host.clientPolicies`)
//! - `S-Vault`: [`ClientVaultRefs`], [`ControlledHostVaultRefs`], [`HostVaultRefs`]

pub mod client;
pub mod host;
pub mod profile;

pub use client::*;
pub use host::*;
pub use profile::*;

use crate::error::{Result, SettingsError};
use serde::{Deserialize, Serialize};

/// Canonical schema version constant (`schemaVersion: 2`).
pub const SCHEMA_VERSION: u32 = 2;

/// Embedded JSON Schema v2 (`schema/piulink-settings-v2.schema.json`).
pub const SCHEMA_V2_JSON: &str = include_str!("../../schema/piulink-settings-v2.schema.json");

/// Root settings document matching `piulink-settings-v2.schema.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsDocument {
    /// Monotonic schema version for deterministic migrations (must be `2`).
    pub schema_version: u32,
    /// Monotonic CAS (Compare-And-Swap) revision counter incremented on every atomic commit.
    pub revision: u64,
    /// RFC 3339 UTC timestamp of the last atomic commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    /// Client namespace (`G-Client`, `H-Profile`, `T-Preset`, client `S-Vault` refs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<ClientNamespace>,
    /// Host namespace (`G-Host`, `C-Policy`, host `S-Vault` refs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<HostNamespace>,
}

impl Default for SettingsDocument {
    fn default() -> Self {
        Self::new_client_only()
    }
}

impl SettingsDocument {
    /// Create a new v2 document initialized with the `client` namespace only (user-mode default).
    pub fn new_client_only() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            revision: 0,
            updated_at: None,
            client: Some(ClientNamespace::default()),
            host: None,
        }
    }

    /// Create a new v2 document initialized with the `host` namespace only (service-mode default).
    pub fn new_host_only() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            revision: 0,
            updated_at: None,
            client: None,
            host: Some(HostNamespace::default()),
        }
    }

    /// Create a new v2 document with both `client` and `host` namespaces populated.
    pub fn new_full() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            revision: 0,
            updated_at: None,
            client: Some(ClientNamespace::default()),
            host: Some(HostNamespace::default()),
        }
    }

    /// Validate schema version and structural invariants (port ranges, bounds, unique hostUuids).
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(SettingsError::UnsupportedSchemaVersion {
                found: self.schema_version,
                expected: SCHEMA_VERSION,
            });
        }

        if let Some(client) = &self.client {
            client.validate()?;
        }

        if let Some(host) = &self.host {
            host.validate()?;
        }

        Ok(())
    }

    /// Borrow the `client` namespace or return [`SettingsError::MissingClientNamespace`].
    pub fn client_ref(&self) -> Result<&ClientNamespace> {
        self.client
            .as_ref()
            .ok_or(SettingsError::MissingClientNamespace)
    }

    /// Mutably borrow the `client` namespace, initializing it if absent.
    pub fn client_mut_or_insert(&mut self) -> &mut ClientNamespace {
        self.client.get_or_insert_with(ClientNamespace::default)
    }

    /// Borrow the `host` namespace or return [`SettingsError::MissingHostNamespace`].
    pub fn host_ref(&self) -> Result<&HostNamespace> {
        self.host.as_ref().ok_or(SettingsError::MissingHostNamespace)
    }

    /// Mutably borrow the `host` namespace, initializing it if absent.
    pub fn host_mut_or_insert(&mut self) -> &mut HostNamespace {
        self.host.get_or_insert_with(HostNamespace::default)
    }
}
