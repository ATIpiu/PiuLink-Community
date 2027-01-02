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
    parse_local_hint_entry(invite.local_hints.first()?)
}

/// Parses a single `localHints` token (`192.168.1.8:48989`, `192.168.1.8`, `[fe80::1]:48989`)
/// into `(host, Option<http_port>)`.
pub fn parse_local_hint_entry(hint: &str) -> Option<(String, Option<u16>)> {
    let trimmed = hint.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let mut split = rest.splitn(2, ']');
        let host = split.next()?.to_string();
        let port = split
            .next()
            .and_then(|s| s.strip_prefix(':'))
            .and_then(|p| p.parse::<u16>().ok());
        Some((host, port))
    } else if trimmed.matches(':').count() == 1 {
        if let Some((h, p)) = trimmed.rsplit_once(':') {
            if let Ok(port) = p.parse::<u16>() {
                return Some((h.to_string(), Some(port)));
            }
        }
        Some((trimmed.to_string(), None))
    } else {
        Some((trimmed.to_string(), None))
    }
}

/// Returns all parsed `(host, Option<http_port>)` local LAN hints from an invite.
pub fn all_local_hints(invite: &ParsedHostInvite) -> Vec<(String, Option<u16>)> {
    invite
        .local_hints
        .iter()
        .filter_map(|h| parse_local_hint_entry(h))
        .collect()
}

/// Redacts the `#<secret>` fragment of a PiuLink invite URL to `#<redacted>`.
pub fn redact_invite_url(raw: &str) -> String {
    if let Some((base, _)) = raw.split_once('#') {
        format!("{base}#<redacted>")
    } else {
        raw.to_string()
    }
}

/// Recursively redacts any PiuLink invite URL `#<secret>` fragment inside a JSON value
/// (used by MCP tools and default CLI `local-host status` / `local-host invite status` outputs).
pub fn redact_invite_secrets_in_json(val: &mut serde_json::Value) {
    match val {
        serde_json::Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if let serde_json::Value::String(s) = v {
                    let is_invite_key = matches!(
                        k.as_str(),
                        "link" | "inviteUrl" | "inviteLink" | "invite_url" | "invite_link"
                    );
                    if s.contains("/join#") || (is_invite_key && s.contains('#')) {
                        *s = redact_invite_url(s);
                    }
                } else {
                    redact_invite_secrets_in_json(v);
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr.iter_mut() {
                redact_invite_secrets_in_json(item);
            }
        }
        serde_json::Value::String(s) => {
            if s.contains("/join#") {
                *s = redact_invite_url(s);
            }
        }
        _ => {}
    }
}

/// Decodes a 64-hex `accessSecret` from a parsed invite into the 32-byte Base64 proof token
/// expected by Companion Marker `0x01` (`Proof.invitation`).
pub fn decode_invite_access_secret_b64(parsed: &ParsedHostInvite) -> Option<String> {
    let hex = parsed.access_secret.as_deref()?.trim();
    if hex.len() != 64 {
        return None;
    }
    let bytes: Option<Vec<u8>> = (0..32)
        .map(|j| u8::from_str_radix(&hex[j * 2..j * 2 + 2], 16).ok())
        .collect();
    bytes.map(|b| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b))
}

/// Normalizes an optional `invitation` argument (which may be a `/join#` URL, a 9-digit remote
/// code, a 64-hex `accessSecret`, or an already-Base64 token) or falls back to `stored_invite`'s
/// `accessSecret` so Companion Marker `0x01` receives the exact 32-byte Base64 secret token.
pub fn resolve_invitation_proof_b64(
    raw: Option<&str>,
    stored_invite: Option<&ParsedHostInvite>,
    configured_servers: &[String],
) -> Option<String> {
    if let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) {
        if trimmed.contains("/join#") {
            if let Ok(parsed) = parse_invite_link(trimmed) {
                return decode_invite_access_secret_b64(&parsed);
            }
            return None;
        }
        if let Some(code) = piulink_tunnel::mobile_compat::normalize_remote_code(trimmed) {
            if let Some(inv) = stored_invite {
                if let Some(tok) = decode_invite_access_secret_b64(inv) {
                    return Some(tok);
                }
            }
            if let Ok(resolved) =
                piulink_tunnel::mobile_compat::resolve_remote_code(configured_servers, &code)
            {
                if let Ok(parsed) = parse_invite_link(&resolved.invite_url) {
                    return decode_invite_access_secret_b64(&parsed);
                }
            }
            return None;
        }
        if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            let bytes: Option<Vec<u8>> = (0..32)
                .map(|j| u8::from_str_radix(&trimmed[j * 2..j * 2 + 2], 16).ok())
                .collect();
            return bytes
                .map(|b| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b));
        }
        return Some(trimmed.to_string());
    }
    stored_invite.and_then(decode_invite_access_secret_b64)
}

/// Private (`0o600`) per-host invite credential store (`host-invites.json`) so hosts imported
/// via 9-digit remote codes or `/piulink/join#` links retain their P2P tunnel credentials across
/// GUI & CLI operations when `localHints` private LAN IPs are unreachable across NAT.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInviteStore {
    #[serde(default)]
    pub invites: std::collections::BTreeMap<String, String>,
}

impl HostInviteStore {
    pub fn load(path: &std::path::Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &std::path::Path) -> Result<()> {
        let raw = serde_json::to_string_pretty(self)?;
        piulink_client_app::write_file_atomic(path, raw.as_bytes())
    }

    pub fn put(&mut self, host_uuid: &str, invite_url: &str) {
        let key = host_uuid.trim().to_ascii_lowercase();
        let url = invite_url.trim();
        if !key.is_empty() && !url.is_empty() {
            self.invites.insert(key, url.to_string());
        }
    }

    pub fn get(&self, host_uuid: &str) -> Option<&str> {
        let key = host_uuid.trim().to_ascii_lowercase();
        self.invites.get(&key).map(String::as_str)
    }

    pub fn get_parsed(&self, host_uuid: &str) -> Option<ParsedHostInvite> {
        let url = self.get(host_uuid)?;
        parse_invite_link(url).ok()
    }

    pub fn remove(&mut self, host_uuid: &str) -> bool {
        let key = host_uuid.trim().to_ascii_lowercase();
        self.invites.remove(&key).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_invite_secret_fragments_in_nested_json() {
        let secret_url = format!(
            "https://47.93.41.226:8443/piulink/join#{}.11111111-2222-3333-4444-555555555555.{}.{}.192.168.1.30:48989",
            "a".repeat(64),
            "B".repeat(64),
            "C".repeat(64),
        );
        let mut payload = serde_json::json!({
            "serviceActive": true,
            "inviteStatus": {
                "enabled": true,
                "link": secret_url
            }
        });
        redact_invite_secrets_in_json(&mut payload);
        assert_eq!(
            payload["inviteStatus"]["link"].as_str().unwrap(),
            "https://47.93.41.226:8443/piulink/join#<redacted>"
        );
    }

    #[test]
    fn extracts_base64_invitation_proof_from_invite_url_or_hex() {
        let url = format!(
            "https://47.93.41.226:8443/piulink/join#{}.11111111-2222-3333-4444-555555555555.{}.{}.10.88.77.66:48989",
            "a".repeat(64),
            "B".repeat(64),
            "01".repeat(32),
        );
        let parsed = parse_invite_link(&url).unwrap();
        let b64 = resolve_invitation_proof_b64(Some(&url), None, &[]).unwrap();
        let decoded = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &b64).unwrap();
        assert_eq!(decoded, vec![0x01u8; 32]);
        assert_eq!(
            resolve_invitation_proof_b64(Some("123 456 789"), Some(&parsed), &[]).as_deref(),
            Some(b64.as_str())
        );
    }
}
