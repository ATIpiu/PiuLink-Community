//! PiuLink Host invite link parsing and P2P direct-connect helpers.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

pub const OFFICIAL_RENDEZVOUS_BASE: &str = "https://47.93.41.226:8443/piulink/";
pub const DEFAULT_RENDEZVOUS_SERVERS: &[&str] = &[
    "https://47.93.41.226:8443/piulink/",
    "https://atipiu.org:8443/piulink/",
];

pub fn default_rendezvous_servers() -> Vec<String> {
    DEFAULT_RENDEZVOUS_SERVERS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

/// Normalizes a single rendezvous server URL (`"official"` -> `OFFICIAL_RENDEZVOUS_BASE`).
pub fn normalize_rendezvous_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("official") {
        return Ok(OFFICIAL_RENDEZVOUS_BASE.to_string());
    }
    if !trimmed.starts_with("https://") {
        bail!("打洞服务器地址必须使用 https:// 协议: {trimmed}");
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        bail!("打洞服务器地址不能包含空白或控制字符: {trimmed}");
    }
    if trimmed
        .chars()
        .any(|c| matches!(c, '?' | '#' | '&' | '\\' | '@'))
    {
        bail!("打洞服务器地址不能包含查询参数或凭据字符: {trimmed}");
    }
    let rest = &trimmed["https://".len()..];
    let (authority, path_rest) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        bail!("无效的打洞服务器地址: {trimmed}");
    }
    let trimmed_path = path_rest.trim_end_matches('/');
    if !matches!(trimmed_path, "" | "/piulink") {
        bail!("打洞服务器路径仅支持 / 或 /piulink/: {trimmed}");
    }
    Ok(format!("https://{authority}/piulink/"))
}

/// Parses multiline / comma / semicolon separated rendezvous servers into a deduplicated list.
/// Empty input or `"official"` / `"default"` expands to `DEFAULT_RENDEZVOUS_SERVERS`.
pub fn normalize_rendezvous_servers_text(raw: &str) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut push_unique = |url: String| {
        if !out.iter().any(|existing| existing.eq_ignore_ascii_case(&url)) {
            out.push(url);
        }
    };

    for token in raw.split(|c| matches!(c, '\n' | '\r' | ',' | ';')) {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.eq_ignore_ascii_case("official") || trimmed.eq_ignore_ascii_case("default") {
            for def in DEFAULT_RENDEZVOUS_SERVERS {
                push_unique((*def).to_string());
            }
        } else {
            push_unique(normalize_rendezvous_url(trimmed)?);
        }
    }

    if out.is_empty() {
        return Ok(default_rendezvous_servers());
    }
    Ok(out)
}

/// Normalizes a persisted list of rendezvous servers, falling back to `DEFAULT_RENDEZVOUS_SERVERS`.
pub fn normalize_rendezvous_servers_list(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push_unique = |url: String| {
        if !out.iter().any(|existing| existing.eq_ignore_ascii_case(&url)) {
            out.push(url);
        }
    };

    for item in list {
        let trimmed = item.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("https://invite.piulink.app/") {
            continue;
        }
        if trimmed.eq_ignore_ascii_case("official") || trimmed.eq_ignore_ascii_case("default") {
            for def in DEFAULT_RENDEZVOUS_SERVERS {
                push_unique((*def).to_string());
            }
        } else if let Ok(norm) = normalize_rendezvous_url(trimmed) {
            push_unique(norm);
        }
    }

    if out.is_empty() {
        default_rendezvous_servers()
    } else {
        out
    }
}

/// Builds the deduplicated candidate rendezvous server list:
/// `[invite.service_base] + configured_servers`.
pub fn build_candidate_servers(invite_service_base: &str, configured: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push_unique = |url: String| {
        if !out.iter().any(|existing| existing.eq_ignore_ascii_case(&url)) {
            out.push(url);
        }
    };

    if let Ok(primary) = normalize_rendezvous_url(invite_service_base) {
        push_unique(primary);
    }
    for srv in normalize_rendezvous_servers_list(configured) {
        push_unique(srv);
    }
    if out.is_empty() {
        default_rendezvous_servers()
    } else {
        out
    }
}

/// Returns `true` if `ip` is in the Clash / Mihomo / Surge TUN fake-IP range `198.18.0.0/15`.
pub fn is_clash_fake_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let b = v4.octets();
            b[0] == 198 && (b[1] == 18 || b[1] == 19)
        }
        IpAddr::V6(v6) => v6
            .to_ipv4_mapped()
            .is_some_and(|v4| is_clash_fake_ip(IpAddr::V4(v4))),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedHostInvite {
    pub service_base: String,
    pub room: String,
    pub host_id: String,
    #[serde(default)]
    pub host_key: Option<String>,
    #[serde(default)]
    pub access_secret: Option<String>,
    #[serde(default)]
    pub local_hints: Vec<String>,
}

/// Parses a PiuLink Host invite link (`https://<authority>/piulink/join#<room>.<hostId>[.<hostKey>.<accessSecret>.<localHints>]`)
/// matching `packages/rendezvous/HostInvite.cs:Parse`, and filters out Clash/TUN `198.18.0.0/15` hints.
pub fn parse_invite_link(input: &str) -> Result<ParsedHostInvite> {
    let trimmed = input.trim();
    let Some(marker) = trimmed.find("/piulink/join#") else {
        bail!("invalid PiuLink invite link: missing /piulink/join#");
    };
    let authority_part = &trimmed[..marker];
    if !authority_part.starts_with("https://")
        || authority_part["https://".len()..].is_empty()
        || authority_part["https://".len()..].contains('/')
        || authority_part
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '?' | '#' | '\\' | '@'))
    {
        bail!("invalid invite service authority: {authority_part}");
    }
    let service_base = format!("{authority_part}/piulink/");
    let fragment = &trimmed[marker + "/piulink/join#".len()..];
    let parts: Vec<&str> = fragment.splitn(5, '.').collect();
    if parts.len() != 2 && parts.len() != 5 {
        bail!("invalid PiuLink invite fragment structure");
    }
    let room = parts[0];
    let host_id = parts[1];
    if room.len() != 64 || !room.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        bail!("invalid invite room hash");
    }
    if host_id.len() != 36
        || host_id.as_bytes().get(8) != Some(&b'-')
        || host_id.as_bytes().get(13) != Some(&b'-')
        || host_id.as_bytes().get(18) != Some(&b'-')
        || host_id.as_bytes().get(23) != Some(&b'-')
    {
        bail!("invalid invite hostId UUID");
    }

    if parts.len() == 2 {
        return Ok(ParsedHostInvite {
            service_base,
            room: room.to_string(),
            host_id: host_id.to_string(),
            host_key: None,
            access_secret: None,
            local_hints: Vec::new(),
        });
    }

    let host_key = parts[2];
    let access_secret = parts[3];
    if host_key.len() != 64
        || !host_key
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
        || access_secret.len() != 64
        || !access_secret
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
    {
        bail!("invalid invite hostKey or accessSecret");
    }
    let raw_hints = parts[4];
    if raw_hints.len() > 192 {
        bail!("invite local hints exceed maximum length");
    }
    let mut local_hints = Vec::new();
    if !raw_hints.is_empty() {
        for hint in raw_hints.split('~').take(4) {
            let ip_text = if let Some(rest) = hint.strip_prefix('[') {
                rest.split(']').next().unwrap_or("")
            } else {
                hint.split(':').next().unwrap_or(hint)
            };
            if let Ok(ip) = ip_text.parse::<IpAddr>() {
                if !is_clash_fake_ip(ip) {
                    local_hints.push(hint.to_string());
                }
            }
        }
    }

    Ok(ParsedHostInvite {
        service_base,
        room: room.to_string(),
        host_id: host_id.to_string(),
        host_key: Some(host_key.to_string()),
        access_secret: Some(access_secret.to_string()),
        local_hints,
    })
}

/// Extracts the best local LAN endpoint (host, port) from a parsed invite link, if present.
pub fn best_local_hint(invite: &ParsedHostInvite) -> Option<(String, Option<u16>)> {
    let hint = invite.local_hints.first()?;
    if let Some(rest) = hint.strip_prefix('[') {
        let mut split = rest.splitn(2, ']');
        let host = split.next()?.to_string();
        let port = split
            .next()
            .and_then(|s| s.strip_prefix(':'))
            .and_then(|p| p.parse::<u16>().ok());
        Some((host, port))
    } else if let Some((h, p)) = hint.rsplit_once(':') {
        if let Ok(port) = p.parse::<u16>() {
            return Some((h.to_string(), Some(port)));
        }
        Some((hint.clone(), None))
    } else {
        Some((hint.clone(), None))
    }
}
