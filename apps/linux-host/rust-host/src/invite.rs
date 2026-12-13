//! Invite link enable/rotate/disable and rendezvous registration payload builder.

use crate::host_state::{encode_upper_hex, now_epoch_secs, HostStateStore};
use anyhow::{bail, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};

pub const OFFICIAL_INVITE_SERVICE: &str = "https://invite.piulink.app/";
pub const INVITE_TTL_SECS: u64 = 90;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RendezvousRegistrationPayload {
    pub version: u32,
    pub host_fingerprint: String,
    pub owner_token: String,
    pub service_url: String,
    pub http_port: u16,
    pub ttl_secs: u64,
    pub generated_at_epoch_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteStatusReport {
    pub enabled: bool,
    pub allow_public_direct: bool,
    pub service_url: String,
    pub link: Option<String>,
    pub http_port: u16,
}

/// Normalizes an invite rendezvous service URL (`"official"` maps to `OFFICIAL_INVITE_SERVICE`).
pub fn normalize_service_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("official") {
        return Ok(OFFICIAL_INVITE_SERVICE.to_string());
    }
    if !trimmed.starts_with("https://") {
        bail!("Invite service URL must use https:// (or 'official').");
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("Invalid invite service URL: contains whitespace or control characters.");
    }
    if trimmed.contains('?') || trimmed.contains('#') || trimmed.contains('&') {
        bail!("Invalid invite service URL: query/fragment delimiters are not permitted.");
    }
    let rest = &trimmed["https://".len()..];
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        bail!("Invalid invite service URL authority: {trimmed}");
    }
    let normalized = if trimmed.ends_with('/') {
        trimmed.to_string()
    } else {
        format!("{trimmed}/")
    };
    Ok(normalized)
}

pub fn generate_owner_token() -> String {
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    encode_upper_hex(&bytes)
}

fn percent_encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~');
        if unreserved {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

pub fn format_invite_link(
    host_fingerprint: &str,
    owner_token: &str,
    service_url: &str,
    http_port: u16,
) -> String {
    let host_enc = percent_encode_query_value(host_fingerprint);
    let token_enc = percent_encode_query_value(owner_token);
    let service_enc = percent_encode_query_value(service_url);
    format!(
        "piulink://invite?host={host_enc}&token={token_enc}&port={http_port}&service={service_enc}"
    )
}

pub struct InviteManager;

impl InviteManager {
    pub fn status(store: &HostStateStore) -> InviteStatusReport {
        let data = store.data();
        InviteStatusReport {
            enabled: data.allow_public_direct && data.invite.enabled && data.invite.owner_token.is_some(),
            allow_public_direct: data.allow_public_direct,
            service_url: data.invite.service_url.clone(),
            link: if data.allow_public_direct && data.invite.enabled {
                data.invite.last_link.clone()
            } else {
                None
            },
            http_port: data.active_http_port(),
        }
    }

    pub fn set_service(store: &mut HostStateStore, service: &str) -> Result<String> {
        if store.data().invite.enabled {
            bail!("Stop the active invitation before changing its service.");
        }
        let normalized = normalize_service_url(service)?;
        store.data_mut().invite.service_url = normalized.clone();
        store.save()?;
        Ok(normalized)
    }

    pub fn enable(store: &mut HostStateStore) -> Result<(String, RendezvousRegistrationPayload)> {
        if !store.data().allow_public_direct {
            bail!("Public direct connections are disabled. Enable public-direct before creating an invitation.");
        }
        let owner_token = store
            .data()
            .invite
            .owner_token
            .clone()
            .unwrap_or_else(generate_owner_token);
        let service_url = store.data().invite.service_url.clone();
        let http_port = store.data().active_http_port();
        let fp = store.host_fingerprint().to_string();
        let link = format_invite_link(&fp, &owner_token, &service_url, http_port);

        let inv = &mut store.data_mut().invite;
        inv.enabled = true;
        inv.owner_token = Some(owner_token.clone());
        inv.last_link = Some(link.clone());
        store.save()?;

        let payload = RendezvousRegistrationPayload {
            version: 1,
            host_fingerprint: fp,
            owner_token,
            service_url,
            http_port,
            ttl_secs: INVITE_TTL_SECS,
            generated_at_epoch_secs: now_epoch_secs(),
        };
        Ok((link, payload))
    }

    pub fn rotate(store: &mut HostStateStore) -> Result<(String, RendezvousRegistrationPayload)> {
        if !store.data().allow_public_direct {
            bail!("Public direct connections are disabled. Enable public-direct before rotating an invitation.");
        }
        store.data_mut().invite.owner_token = Some(generate_owner_token());
        Self::enable(store)
    }

    pub fn disable(store: &mut HostStateStore) -> Result<()> {
        let inv = &mut store.data_mut().invite;
        inv.enabled = false;
        inv.owner_token = None;
        inv.last_link = None;
        store.save()
    }

    pub fn build_registration_payload(store: &HostStateStore) -> Option<RendezvousRegistrationPayload> {
        let data = store.data();
        if !data.allow_public_direct || !data.invite.enabled {
            return None;
        }
        let owner_token = data.invite.owner_token.clone()?;
        Some(RendezvousRegistrationPayload {
            version: 1,
            host_fingerprint: data.host_fingerprint.clone(),
            owner_token,
            service_url: data.invite.service_url.clone(),
            http_port: data.active_http_port(),
            ttl_secs: INVITE_TTL_SECS,
            generated_at_epoch_secs: now_epoch_secs(),
        })
    }
}
