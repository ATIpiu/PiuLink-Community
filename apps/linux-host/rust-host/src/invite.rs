//! Invite link enable/rotate/disable and rendezvous registration payload builder.

use crate::host_state::{encode_upper_hex, now_epoch_secs, HostStateStore};
use anyhow::{bail, Context, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const OFFICIAL_INVITE_SERVICE: &str = "https://atipiu.org:8443/piulink/";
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

/// Normalizes an invite rendezvous service URL (`"official"` maps to `OFFICIAL_INVITE_SERVICE`),
/// aligned with `packages/rendezvous/HostInvite.cs:NormalizeService`.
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
    if trimmed
        .chars()
        .any(|c| matches!(c, '?' | '#' | '&' | '\\' | '@'))
    {
        bail!("Invalid invite service URL: query/fragment/credential delimiters are not permitted.");
    }
    let rest = &trimmed["https://".len()..];
    let (authority, path_rest) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        bail!("Invalid invite service URL authority: {trimmed}");
    }
    let trimmed_path = path_rest.trim_end_matches('/');
    if !matches!(trimmed_path, "" | "/piulink") {
        bail!("Invalid invite service URL path (expected / or /piulink/): {trimmed}");
    }
    Ok(format!("https://{authority}/piulink/"))
}

pub fn generate_owner_token() -> String {
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    encode_upper_hex(&bytes)
}

fn encode_lower_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Formats an invite link compatible with `packages/rendezvous/HostInvite.cs`:
/// `<serviceBase>join#<sha256_lower_hex("{owner}\n{hostId}")>.<hostId_uuid_D>`.
pub fn format_invite_link(
    host_id: &str,
    owner_token: &str,
    service_url: &str,
) -> Result<String> {
    let parsed_id = Uuid::parse_str(host_id.trim())
        .with_context(|| format!("invalid UUID host ID for invite link: {host_id}"))?;
    let host_id_d = parsed_id.hyphenated().to_string();
    let service_base = normalize_service_url(service_url)?;
    let room_input = format!("{owner_token}\n{host_id_d}");
    let room = encode_lower_hex(&Sha256::digest(room_input.as_bytes()));
    Ok(format!("{service_base}join#{room}.{host_id_d}"))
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
        let service_url = normalize_service_url(&store.data().invite.service_url)?;
        let http_port = store.data().active_http_port();
        let fp = store.host_fingerprint().to_string();
        let host_id = store.host_id().to_string();
        let link = format_invite_link(&host_id, &owner_token, &service_url)?;

        let inv = &mut store.data_mut().invite;
        inv.enabled = true;
        inv.service_url = service_url.clone();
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
