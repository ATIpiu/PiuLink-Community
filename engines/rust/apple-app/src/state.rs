use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DEFAULT_RENDEZVOUS_SERVERS: &[&str] = &[
    "https://47.93.41.226:8443/piulink/",
];

pub fn default_rendezvous_servers() -> Vec<String> {
    DEFAULT_RENDEZVOUS_SERVERS
        .iter()
        .map(|s| (*s).to_owned())
        .collect()
}

/// Normalizes a rendezvous server URL (`https://host[:port]` or `https://host[:port]/piulink[/]`)
/// into canonical `https://host[:port]/piulink/` form.
pub fn normalize_rendezvous_server(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let (scheme, rest) = trimmed.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    if rest.contains('?') || rest.contains('#') {
        return None;
    }
    let (authority, path_raw) = match rest.split_once('/') {
        Some((a, p)) => (a, p),
        None => (rest, ""),
    };
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let authority_norm = authority.to_ascii_lowercase();
    let trimmed_path = path_raw.trim_matches('/');
    let norm_path = if trimmed_path.is_empty()
        || trimmed_path.eq_ignore_ascii_case("piulink")
        || trimmed_path.eq_ignore_ascii_case("piulink/join")
    {
        "piulink/".to_owned()
    } else if let Some(prefix) = trimmed_path.strip_suffix("/join") {
        format!("{prefix}/")
    } else {
        format!("{trimmed_path}/")
    };
    Some(format!("https://{authority_norm}/{norm_path}"))
}

/// Parses a newline / comma / semicolon separated list of rendezvous servers strictly,
/// returning an empty `Vec` if no valid `https://` URLs are found.
pub fn parse_rendezvous_servers_strict(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split(|c| matches!(c, '\n' | '\r' | ',' | ';')) {
        if let Some(norm) = normalize_rendezvous_server(part) {
            if !out.iter().any(|existing| existing == &norm) {
                out.push(norm);
            }
        }
    }
    out
}

/// Parses a newline / comma / semicolon separated list of rendezvous servers,
/// normalizes each entry, deduplicates preserving order, and falls back to defaults if empty.
pub fn parse_rendezvous_servers(raw: &str) -> Vec<String> {
    let out = parse_rendezvous_servers_strict(raw);
    if out.is_empty() {
        default_rendezvous_servers()
    } else {
        out
    }
}

/// Normalizes and deduplicates a slice of rendezvous server URLs strictly,
/// returning an empty `Vec` if no valid `https://` URLs are found.
pub fn normalize_rendezvous_server_list_strict(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        if let Some(norm) = normalize_rendezvous_server(item) {
            if !out.iter().any(|existing| existing == &norm) {
                out.push(norm);
            }
        }
    }
    out
}

/// Normalizes and deduplicates a slice of rendezvous server URLs, falling back to defaults if empty.
pub fn normalize_rendezvous_server_list(items: &[String]) -> Vec<String> {
    let out = normalize_rendezvous_server_list_strict(items);
    if out.is_empty() {
        default_rendezvous_servers()
    } else {
        out
    }
}

/// Extracts the normalized rendezvous service base from an invite URL such as
/// `https://host:8443/piulink/join#<fragment>`.
pub fn extract_invite_service_base(invite_url: &str) -> Option<String> {
    let before_frag = invite_url.trim().split('#').next()?;
    normalize_rendezvous_server(before_frag)
}

/// Builds deduplicated candidate rendezvous servers `[invite_server] + configured_servers`
/// for concurrent client racing.
pub fn build_candidate_rendezvous_servers(invite_url: &str, configured: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(inv_base) = extract_invite_service_base(invite_url) {
        out.push(inv_base);
    }
    for item in configured {
        if let Some(norm) = normalize_rendezvous_server(item) {
            if !out.iter().any(|existing| existing == &norm) {
                out.push(norm);
            }
        }
    }
    if out.is_empty() {
        default_rendezvous_servers()
    } else {
        out
    }
}

/// Builds a full invite join URL from a normalized service base and fragment.
pub fn invite_join_url(service_base: &str, fragment: &str) -> String {
    let base = normalize_rendezvous_server(service_base)
        .unwrap_or_else(|| DEFAULT_RENDEZVOUS_SERVERS[0].to_owned());
    format!("{base}join#{fragment}")
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RouteEntry {
    pub id: String,
    pub label: String,
    pub address: String,
    pub detail: String,
    pub active: bool,
    pub invite: bool,
    pub use_p2p: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub host_name: String,
    pub remark: String,
    pub address: String,
    pub favorite: bool,
    pub paired: bool,
    pub recent: bool,
    pub authorization_required: bool,
    pub invite: bool,
    pub can_disconnect_p2p: bool,
    pub mac_address: Option<String>,
    pub invite_link: Option<String>,
    pub access_marker: bool,
    pub preferred_route_id: Option<String>,
    pub routes: Vec<RouteEntry>,
    pub history: Vec<String>,
    pub apps: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_override: Option<StreamSettingsState>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MenuPosition {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredHost {
    pub name: String,
    pub address: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub name: String,
    pub detail: String,
    pub available: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PromptState {
    pub title: String,
    pub waiting: bool,
    pub host: String,
    pub fingerprint: String,
    pub message: String,
    pub can_request_owner: bool,
    pub confirm: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub remaining_attempts: Option<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DisplayOption {
    pub id: String,
    pub label: String,
    pub selected: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppItem {
    pub name: String,
    pub recent: bool,
    pub favorite: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UpdatesState {
    pub has_offered: bool,
    pub offered_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offered_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offered_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub previous_installer: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateReleaseInfo {
    pub version: String,
    pub tag: String,
    pub name: String,
    pub sha256: String,
}

fn parse_u64_strict(part: &str) -> Option<u64> {
    let n = part.parse::<u64>().ok()?;
    (n.to_string() == part).then_some(n)
}

fn parse_semver_triple(raw: &str) -> Option<(u64, u64, u64)> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    if clean.is_empty() {
        return None;
    }
    let mut parts = clean.split('.');
    let major = parse_u64_strict(parts.next()?)?;
    let minor = parse_u64_strict(parts.next()?)?;
    let patch = parse_u64_strict(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn is_newer_semver(candidate: &str, current: &str) -> bool {
    match (parse_semver_triple(candidate), parse_semver_triple(current)) {
        (Some(cand), Some(cur)) => cand > cur,
        _ => false,
    }
}

/// Parses stdout from `piulink-direct update check <channel> <installed>`.
/// Returns `Ok(Some(release))` only when a newer release is available, `Ok(None)` when up to date.
pub fn parse_direct_update_check_json(
    stdout: &str,
    installed: &str,
) -> Result<Option<UpdateReleaseInfo>, String> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() || trimmed == "null" {
        return Ok(None);
    }
    let val: serde_json::Value =
        serde_json::from_str(trimmed).map_err(|e| format!("解析更新响应失败：{e}"))?;
    if val.is_null() {
        return Ok(None);
    }
    let ver = val
        .get("version")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "更新响应缺少 version 字段。".to_owned())?;
    if !is_newer_semver(ver, installed) {
        return Ok(None);
    }
    let tag = val
        .get("tag")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("v{ver}"));
    let name = val
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    let sha256 = val
        .get("sha256")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    Ok(Some(UpdateReleaseInfo {
        version: ver.to_owned(),
        tag,
        name,
        sha256,
    }))
}

/// Unescapes DNS-SD decimal escape sequences (e.g. `\032` -> space) and backslash escapes.
pub fn unescape_dns_sd_label(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            if i + 3 < bytes.len()
                && bytes[i + 1].is_ascii_digit()
                && bytes[i + 2].is_ascii_digit()
                && bytes[i + 3].is_ascii_digit()
            {
                let d0 = (bytes[i + 1] - b'0') as u16;
                let d1 = (bytes[i + 2] - b'0') as u16;
                let d2 = (bytes[i + 3] - b'0') as u16;
                let val = d0 * 100 + d1 * 10 + d2;
                if val <= 255 {
                    out.push(val as u8);
                    i += 4;
                    continue;
                }
            }
            out.push(bytes[i + 1]);
            i += 2;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_owned())
}

/// Parses `dns-sd -B _nvstream._tcp local.` output, tracking Add/Rmv events in order.
pub fn parse_dns_sd_browse_instances(output: &str) -> Vec<String> {
    let mut active = std::collections::BTreeSet::new();
    for line in output.lines() {
        let mut tokens = line.split_whitespace();
        let _ts = tokens.next();
        let Some(action) = tokens.next() else {
            continue;
        };
        if action != "Add" && action != "Rmv" {
            continue;
        }
        let name = if let Some(idx) = line.find("_nvstream._tcp.") {
            line[idx + "_nvstream._tcp.".len()..].trim()
        } else if let Some(idx) = line.find("_nvstream._tcp") {
            line[idx + "_nvstream._tcp".len()..].trim()
        } else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let unescaped = unescape_dns_sd_label(name);
        if action == "Add" {
            active.insert(unescaped);
        } else {
            active.remove(&unescaped);
        }
    }
    active.into_iter().collect()
}

/// Parses `dns-sd -L <instance> _nvstream._tcp local.` output into `(host, port)` targets.
pub fn parse_dns_sd_lookup_targets(output: &str) -> Vec<(String, u16)> {
    let mut out = Vec::new();
    for line in output.lines() {
        let Some(pos) = line.find("can be reached at ") else {
            continue;
        };
        let rest = &line[pos + "can be reached at ".len()..];
        let host_port = rest.split_whitespace().next().unwrap_or("");
        let Some((host, port_str)) = host_port.rsplit_once(':') else {
            continue;
        };
        let Ok(port) = port_str.parse::<u16>() else {
            continue;
        };
        let host_clean = unescape_dns_sd_label(host.trim_end_matches('.'));
        if !host_clean.is_empty() {
            let entry = (host_clean, port);
            if !out.contains(&entry) {
                out.push(entry);
            }
        }
    }
    out
}

/// Parses `dns-sd -G v4v6 <host>` output into IP addresses (IPv4 preferred first).
pub fn parse_dns_sd_addr_ips(output: &str) -> Vec<std::net::IpAddr> {
    let mut v4 = Vec::new();
    let mut v6 = Vec::new();
    for line in output.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 6 || tokens[1] != "Add" {
            continue;
        }
        for tok in tokens.iter().skip(4) {
            let clean = tok.split('%').next().unwrap_or(tok);
            if let Ok(ip) = clean.parse::<std::net::IpAddr>() {
                match ip {
                    std::net::IpAddr::V4(a) if !v4.contains(&std::net::IpAddr::V4(a)) => {
                        v4.push(std::net::IpAddr::V4(a));
                    }
                    std::net::IpAddr::V6(a) if !v6.contains(&std::net::IpAddr::V6(a)) => {
                        v6.push(std::net::IpAddr::V6(a));
                    }
                    _ => {}
                }
                break;
            }
        }
    }
    v4.extend(v6);
    v4
}

/// Parses `/usr/sbin/arp -an` output into candidate RFC1918/CGNAT LAN IPv4 addresses,
/// excluding incomplete entries, broadcast/multicast, loopback, and Clash TUN (`198.18.0.0/15`).
pub fn parse_arp_an_lan_ipv4s(output: &str) -> Vec<std::net::Ipv4Addr> {
    let mut out = Vec::new();
    for line in output.lines() {
        if line.contains("(incomplete)") || line.contains("permanent") {
            continue;
        }
        let Some(open) = line.find('(') else {
            continue;
        };
        let Some(close) = line[open + 1..].find(')') else {
            continue;
        };
        let ip_str = &line[open + 1..open + 1 + close];
        let Ok(ip) = ip_str.parse::<std::net::Ipv4Addr>() else {
            continue;
        };
        let [a, b, _, d] = ip.octets();
        let is_private_or_cgnat = a == 10
            || (a == 172 && (16..=31).contains(&b))
            || (a == 192 && b == 168)
            || (a == 100 && (64..=127).contains(&b));
        if !is_private_or_cgnat || d == 0 || d == 255 || ip.is_loopback() || ip.is_multicast() {
            continue;
        }
        if !out.contains(&ip) {
            out.push(ip);
        }
    }
    out
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LiveOutput {
    pub key: String,
    pub name: String,
    pub active: bool,
    #[serde(rename = "virtual")]
    pub is_virtual: bool,
    pub capture: bool,
    pub capture_allowed: bool,
    pub remove_allowed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LiveTelemetry {
    pub fps: f64,
    pub rendered_fps: f64,
    pub received_mbps: f64,
    pub loss_percent: f64,
    pub rtt_ms: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LiveStreamState {
    pub active: bool,
    pub available: bool,
    pub busy: bool,
    pub current_width: u32,
    pub current_height: u32,
    pub current_fps: u32,
    pub auto_bitrate: bool,
    pub bitrate_kbps: u32,
    pub ceiling_kbps: u32,
    pub bitrate_presets_mbps: Vec<u32>,
    pub bitrate_status: String,
    pub resolutions: Vec<String>,
    pub fps_options: Vec<u32>,
    pub display_detail: String,
    pub muted: bool,
    pub mic_available: bool,
    pub mic_state: String,
    pub mic_detail: String,
    pub local_cursor: bool,
    pub hud: bool,
    #[serde(default)]
    pub hud_mode: String,
    pub compact: bool,
    pub fullscreen: bool,
    pub windows_super_screen: Option<bool>,
    pub can_create_virtual_display: bool,
    pub outputs: Vec<LiveOutput>,
    pub telemetry: Option<LiveTelemetry>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub view_only: bool,
    #[serde(default)]
    pub virtual_desktop_resizable: bool,
    #[serde(default)]
    pub virtual_desktop_key: Option<String>,
    #[serde(default)]
    pub virtual_extension_active: bool,
}

impl Default for LiveStreamState {
    fn default() -> Self {
        Self {
            active: false,
            available: false,
            busy: false,
            current_width: 1920,
            current_height: 1080,
            current_fps: 60,
            auto_bitrate: true,
            bitrate_kbps: 20_000,
            ceiling_kbps: 100_000,
            bitrate_presets_mbps: vec![10, 20, 35, 50, 80],
            bitrate_status: String::new(),
            resolutions: vec![
                "1280x720".into(),
                "1920x1080".into(),
                "2560x1440".into(),
                "3840x2160".into(),
            ],
            fps_options: vec![30, 60, 90, 120, 144, 240],
            display_detail: String::new(),
            muted: false,
            mic_available: false,
            mic_state: "off".into(),
            mic_detail: String::new(),
            local_cursor: true,
            hud: false,
            hud_mode: "off".into(),
            compact: false,
            fullscreen: false,
            windows_super_screen: None,
            can_create_virtual_display: true,
            outputs: Vec::new(),
            telemetry: None,
            session_id: None,
            view_only: false,
            virtual_desktop_resizable: false,
            virtual_desktop_key: None,
            virtual_extension_active: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PendingApproval {
    pub id: String,
    pub device_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AuthorizedDevice {
    pub id: String,
    pub key: String,
    pub kind: String,
    pub paired_id: String,
    pub fingerprint: String,
    #[serde(default)]
    pub cert_fingerprint: String,
    pub name: String,
    pub enabled: bool,
    pub trusted: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VirtualDisplayEntry {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostSummaryState {
    pub available: bool,
    pub running: bool,
    pub changing: bool,
    pub can_start: bool,
    pub machine_name: String,
    pub error: Option<String>,
    pub invite_status: Option<String>,
    pub input_access_allowed: bool,
    pub screen_access_allowed: bool,
    pub checking_permissions: bool,
    pub invite_active: bool,
    pub invite_busy: bool,
    pub invite_link: Option<String>,
    pub invite_qr_size: u32,
    pub invite_qr_path: Option<String>,
    pub active_session_peer: Option<String>,
    pub pending_approval: Option<String>,
    pub pending_approval_id: Option<String>,
    pub pending_approval_can_trust: bool,
    #[serde(default)]
    pub remote_code: String,
    #[serde(default)]
    pub temp_password: String,
    #[serde(default)]
    pub temp_password_rotation_mode: String,
    #[serde(default)]
    pub temp_password_rotation_minutes: u32,
    #[serde(default)]
    pub macos_major_version: u32,
    #[serde(default)]
    pub macos_protection_override_ui: bool,
}

impl Default for HostSummaryState {
    fn default() -> Self {
        Self {
            available: true,
            running: true,
            changing: false,
            can_start: true,
            machine_name: "PiuLink Mac".into(),
            error: None,
            invite_status: None,
            input_access_allowed: true,
            screen_access_allowed: true,
            checking_permissions: false,
            invite_active: true,
            invite_busy: false,
            invite_link: Some("https://atipiu.org/piulink/join#stub".into()),
            invite_qr_size: 0,
            invite_qr_path: None,
            active_session_peer: None,
            pending_approval: None,
            pending_approval_id: None,
            pending_approval_can_trust: false,
            remote_code: String::new(),
            temp_password: String::new(),
            temp_password_rotation_mode: "afterUse".into(),
            temp_password_rotation_minutes: 30,
            macos_major_version: 0,
            macos_protection_override_ui: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrustedDeviceItem {
    pub name: String,
    pub fingerprint: String,
    pub created_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PairedDeviceItem {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    #[serde(default)]
    pub trusted: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostTrustedSnapshot {
    pub trusted: Vec<TrustedDeviceItem>,
    pub paired: Vec<PairedDeviceItem>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostSettingsState {
    pub installed: bool,
    pub running: bool,
    pub port: u16,
    pub addresses: Vec<String>,
    pub tailscale_status: String,
    pub has_password: bool,
    pub password_enabled: bool,
    pub password_hash_set: bool,
    pub authorized_device_count: usize,
    pub active_stream_count: usize,
    pub active_session_peer: Option<String>,
    pub fingerprint: String,
    pub virtual_display_status: String,
    pub can_create_virtual_display: bool,
    pub microphone_status: String,
    #[serde(default)]
    pub virtual_mic_installed: bool,
    #[serde(default)]
    pub virtual_speaker_installed: bool,
    #[serde(default)]
    pub virtual_speaker_status: String,
    pub open_ssh_status: String,
    pub auto_start: bool,
    #[serde(default = "default_true")]
    pub silent_start: bool,
    pub allow_public_direct: bool,
    pub public_direct: bool,
    pub session_guardian: bool,
    pub open_ssh_running: bool,
    pub open_ssh_enabled: bool,
    pub ssh_username: String,
    pub ssh_port: u16,
    pub custom_port_enabled: bool,
    pub custom_port: Option<u16>,
    pub companion_status: String,
    pub file_transfer_status: String,
    pub inbox_path: String,
    pub host_language: String,
    pub invite_enabled: bool,
    pub invite_link: Option<String>,
    pub input_access_allowed: bool,
    pub screen_access_allowed: bool,
    pub input_access_status: String,
    pub screen_access_status: String,
    pub pending_approval: Option<PendingApproval>,
    pub authorized_devices: Vec<AuthorizedDevice>,
    pub virtual_displays: Vec<VirtualDisplayEntry>,
    #[serde(default = "default_true")]
    pub super_screen_isolate: bool,
    #[serde(default = "default_true")]
    pub idle_low_fps: bool,
    #[serde(default)]
    pub default_display: String,
    #[serde(default)]
    pub hardware_encoder: String,
    #[serde(default = "default_true")]
    pub unlock_agent_enabled: bool,
    #[serde(default)]
    pub awdl_suppress_enabled: bool,
    #[serde(default)]
    pub audio_route: String,
    #[serde(default)]
    pub audio_sink: String,
    #[serde(default)]
    pub virtual_gamepad_status: String,
    #[serde(default)]
    pub app_translocated: bool,
    #[serde(default)]
    pub app_install_warning: Option<String>,
    #[serde(default)]
    pub app_bundle_path: String,
    #[serde(default)]
    pub gamepad_authorized: bool,
    #[serde(default)]
    pub gamepad_status: String,
    #[serde(default)]
    pub remote_code: String,
    #[serde(default)]
    pub temp_password: String,
    #[serde(default)]
    pub temp_password_rotation_mode: String,
    #[serde(default)]
    pub temp_password_rotation_minutes: u32,
    #[serde(default)]
    pub macos_major_version: u32,
    #[serde(default)]
    pub macos_protection_override_ui: bool,
}

fn default_true() -> bool {
    true
}

impl Default for HostSettingsState {
    fn default() -> Self {
        Self {
            installed: true,
            running: true,
            port: 48989,
            addresses: vec!["127.0.0.1:48989".into()],
            tailscale_status: String::new(),
            has_password: false,
            password_enabled: false,
            password_hash_set: false,
            authorized_device_count: 0,
            active_stream_count: 0,
            active_session_peer: None,
            fingerprint: "RUSTAPPLECORE".into(),
            virtual_display_status: "支持虚拟显示器（最高 240Hz）".into(),
            can_create_virtual_display: true,
            microphone_status: "未检测到虚拟音频驱动（推荐安装 BlackHole 2ch 或 VB-Cable）".into(),
            virtual_mic_installed: false,
            virtual_speaker_installed: false,
            virtual_speaker_status: "未检测到虚拟音频输出（推荐安装 BlackHole 2ch 或 VB-Cable）".into(),
            open_ssh_status: "等待检查系统远程登录服务".into(),
            auto_start: false,
            silent_start: true,
            allow_public_direct: true,
            public_direct: true,
            session_guardian: true,
            open_ssh_running: false,
            open_ssh_enabled: false,
            ssh_username: String::new(),
            ssh_port: 22,
            custom_port_enabled: false,
            custom_port: None,
            companion_status: "就绪".into(),
            file_transfer_status: "就绪".into(),
            inbox_path: "~/Downloads/PiuLink".into(),
            host_language: "system".into(),
            invite_enabled: true,
            invite_link: Some("https://atipiu.org/piulink/join#stub".into()),
            input_access_allowed: true,
            screen_access_allowed: true,
            input_access_status: "已授权".into(),
            screen_access_status: "已授权".into(),
            pending_approval: None,
            authorized_devices: Vec::new(),
            virtual_displays: Vec::new(),
            super_screen_isolate: false,
            idle_low_fps: true,
            default_display: "DISPLAY1 · 2560×1440".into(),
            hardware_encoder: "auto".into(),
            unlock_agent_enabled: true,
            awdl_suppress_enabled: false,
            audio_route: "auto-surround".into(),
            audio_sink: String::new(),
            virtual_gamepad_status: "ViGEm 已就绪".into(),
            app_translocated: false,
            app_install_warning: None,
            app_bundle_path: String::new(),
            gamepad_authorized: false,
            gamepad_status: String::new(),
            remote_code: String::new(),
            temp_password: String::new(),
            temp_password_rotation_mode: "afterUse".into(),
            temp_password_rotation_minutes: 30,
            macos_major_version: 0,
            macos_protection_override_ui: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyMappingRule {
    pub from: u8,
    pub to: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyMapPreset {
    #[default]
    None,
    AutoCrossOs,
    SwapCtrlMeta,
}

impl KeyMapPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::AutoCrossOs => "auto_cross_os",
            Self::SwapCtrlMeta => "swap_ctrl_meta",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" | "auto_cross_os" | "auto-cross-os" => Self::AutoCrossOs,
            "swap" | "swap_ctrl_meta" | "swap-ctrl-meta" | "ctrl_cmd" => Self::SwapCtrlMeta,
            _ => Self::None,
        }
    }
}

pub fn swap_ctrl_meta_rules() -> [KeyMappingRule; 4] {
    [
        KeyMappingRule { from: 0xA2, to: 0x5B },
        KeyMappingRule { from: 0x5B, to: 0xA2 },
        KeyMappingRule { from: 0xA3, to: 0x5C },
        KeyMappingRule { from: 0x5C, to: 0xA3 },
    ]
}

pub fn resolve_effective_rules(
    preset: KeyMapPreset,
    cross_macos: bool,
    custom_rules: &[KeyMappingRule],
) -> Vec<KeyMappingRule> {
    let mut table = [0u8; 256];
    let apply_swap = match preset {
        KeyMapPreset::None => false,
        KeyMapPreset::SwapCtrlMeta => true,
        KeyMapPreset::AutoCrossOs => cross_macos,
    };
    if apply_swap {
        for r in swap_ctrl_meta_rules() {
            table[r.from as usize] = r.to;
        }
    }
    for r in custom_rules {
        if r.from != 0 && r.to != 0 {
            table[r.from as usize] = if r.from == r.to { 0 } else { r.to };
        }
    }
    let mut out = Vec::new();
    for from in 1u16..=255 {
        let to = table[from as usize];
        if to != 0 && to != from as u8 {
            out.push(KeyMappingRule { from: from as u8, to });
        }
    }
    out
}

pub fn format_spec(rules: &[KeyMappingRule]) -> String {
    rules
        .iter()
        .filter(|r| r.from != 0 && r.to != 0 && r.from != r.to)
        .map(|r| format!("{}={}", r.from, r.to))
        .collect::<Vec<_>>()
        .join(",")
}

/// Checks whether a remote host is macOS, preferring explicit `remote_os` metadata
/// when available and falling back to hostname/display-name heuristics otherwise.
pub fn is_likely_macos_host_with_os(
    remote_os: Option<&str>,
    host_name: &str,
    display_name: &str,
) -> bool {
    if let Some(os) = remote_os.map(str::trim).filter(|s| !s.is_empty()) {
        let lower = os.to_ascii_lowercase();
        if lower.contains("macos")
            || lower.contains("darwin")
            || lower.contains("osx")
            || lower.contains("os x")
            || lower == "mac"
        {
            return true;
        }
        if lower.contains("win")
            || lower.contains("linux")
            || lower.contains("ubuntu")
            || lower.contains("debian")
            || lower.contains("fedora")
            || lower.contains("arch")
            || lower.contains("android")
            || lower.contains("ios")
            || lower.contains("harmony")
        {
            return false;
        }
    }
    is_likely_macos_host(host_name, display_name)
}

/// Heuristic for whether a remote host is macOS so `AutoCrossOs` on macOS client
/// automatically activates Command<->Ctrl swap when connecting to Windows/Linux hosts.
pub fn is_likely_macos_host(host_name: &str, display_name: &str) -> bool {
    for raw in [host_name, display_name] {
        let lower = raw.trim().to_ascii_lowercase();
        if lower.is_empty() {
            continue;
        }
        if lower.contains("macos")
            || lower.contains("darwin")
            || lower.contains("macbook")
            || lower.contains("imac")
            || lower.contains("mac mini")
            || lower.contains("mac-mini")
            || lower.contains("macmini")
            || lower.contains("mac studio")
            || lower.contains("mac-studio")
            || lower.contains("mac pro")
            || lower.contains("mac-pro")
            || lower.contains("piulink mac")
        {
            return true;
        }
    }
    false
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StreamSettingsState {
    pub resolution: String,
    pub fps: String,
    pub bitrate: u32,
    pub bitrate_mode: String,
    pub host_gamepad: String,
    pub host_microphone: String,
    pub codec: String,
    pub display_mode: String,
    pub audio_mode: String,
    pub hdr: bool,
    pub yuv444: bool,
    pub color_range: String,
    pub display_scale_percent: u32,
    pub content_adaptive: bool,
    pub hold_quality_on_loss: bool,
    pub gather_windows: bool,
    pub desktop_mouse: bool,
    #[serde(default = "default_cursor_scale_percent")]
    pub cursor_scale_percent: u16,
    pub vsync: bool,
    pub frame_pacing: bool,
    pub audio_on_host: bool,
    pub mute_on_blur: bool,
    pub multiple_gamepads: bool,
    pub capture_system_keys: String,
    #[serde(default = "default_key_map_preset")]
    pub key_map_preset: String,
    #[serde(default)]
    pub key_mappings: Vec<KeyMappingRule>,
    #[serde(default)]
    pub auto_microphone_on_demand: bool,
    pub background_gamepad: bool,
    pub swap_gamepad_face_buttons: bool,
    pub gamepad_deadzone_percent: u32,
    pub mac_clipboard: bool,
    pub share_clipboard: bool,
    #[serde(default = "default_true")]
    pub clipboard_privacy_filter: bool,
    #[serde(default = "default_true")]
    pub virtual_file_drag: bool,
    #[serde(default)]
    pub privacy_screen: bool,
    #[serde(default)]
    pub show_perf_overlay: bool,
    #[serde(default)]
    pub show_virtual_gamepad: bool,
    #[serde(default)]
    pub custom_rendezvous_servers: Vec<String>,
    #[serde(default = "default_audio_sink")]
    pub audio_sink: String,
    #[serde(default)]
    pub portrait_super_screen: bool,
    #[serde(default = "default_true")]
    pub smart_display: bool,
    pub shared_rust: bool,
    pub display_id: String,
    pub engine_path: String,
}

fn default_audio_sink() -> String {
    "default".into()
}

fn default_key_map_preset() -> String {
    "none".into()
}

fn default_cursor_scale_percent() -> u16 {
    100
}

impl Default for StreamSettingsState {
    fn default() -> Self {
        Self {
            resolution: "1920x1080".into(),
            fps: "60".into(),
            bitrate: 20_000,
            bitrate_mode: "balanced".into(),
            host_gamepad: "default".into(),
            host_microphone: "auto".into(),
            codec: "auto".into(),
            display_mode: "windowed".into(),
            audio_mode: "stereo".into(),
            hdr: false,
            yuv444: false,
            color_range: "auto".into(),
            display_scale_percent: 0,
            content_adaptive: false,
            hold_quality_on_loss: false,
            gather_windows: false,
            desktop_mouse: true,
            cursor_scale_percent: default_cursor_scale_percent(),
            vsync: true,
            frame_pacing: true,
            audio_on_host: false,
            mute_on_blur: false,
            multiple_gamepads: false,
            capture_system_keys: "always".into(),
            key_map_preset: default_key_map_preset(),
            key_mappings: Vec::new(),
            auto_microphone_on_demand: false,
            background_gamepad: false,
            swap_gamepad_face_buttons: false,
            gamepad_deadzone_percent: 7,
            mac_clipboard: true,
            share_clipboard: true,
            clipboard_privacy_filter: true,
            virtual_file_drag: true,
            privacy_screen: false,
            show_perf_overlay: false,
            show_virtual_gamepad: false,
            custom_rendezvous_servers: Vec::new(),
            audio_sink: default_audio_sink(),
            portrait_super_screen: false,
            smart_display: true,
            shared_rust: true,
            display_id: String::new(),
            engine_path: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AppleAppState {
    pub is_ios: bool,
    pub is_mac: bool,
    #[serde(default)]
    pub update_channel: String,
    pub app_store: bool,
    pub version: String,
    pub machine_name: String,
    pub selected: Option<DeviceEntry>,
    pub busy: bool,
    pub error: String,
    pub modal: Option<String>,
    pub active_view: String,
    pub menu: Option<MenuPosition>,
    pub settings_scope: String,
    pub settings_tab: String,
    pub host_tab: String,
    pub theme: String,
    pub transparent: bool,
    pub reduced_motion: bool,
    #[serde(skip)]
    pub user_transparent: bool,
    #[serde(skip)]
    pub system_reduce_transparency: bool,
    #[serde(skip)]
    pub user_reduced_motion: bool,
    #[serde(skip)]
    pub system_reduced_motion: bool,
    pub default_port: u16,
    pub custom_port: Option<u16>,
    pub input_address: Option<String>,
    pub input_revision: u32,
    pub selected_device_id: Option<String>,
    pub selected_display_id: Option<String>,
    pub awaiting_access: bool,
    pub pairing_in_progress: bool,
    pub connecting: bool,
    pub p2p_connected: bool,
    pub status: String,
    pub form_error: Option<String>,
    pub toast: Option<String>,
    pub last_ssh_url: Option<String>,
    pub last_external_url: Option<String>,
    pub diagnostics_summary: String,
    pub logs_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer_browser: Option<serde_json::Value>,
    pub engine_path: String,
    pub prefs: BTreeMap<String, serde_json::Value>,
    pub devices: Vec<DeviceEntry>,
    pub discovered: Vec<DiscoveredHost>,
    pub history: Vec<HistoryItem>,
    pub prompt: Option<PromptState>,
    pub routes: Vec<RouteEntry>,
    pub displays: Vec<DisplayOption>,
    pub apps_verified: bool,
    pub apps_error: Option<String>,
    pub apps: Vec<AppItem>,
    pub updates: UpdatesState,
    pub host_summary: HostSummaryState,
    pub host_trusted: HostTrustedSnapshot,
    pub host_settings: HostSettingsState,
    pub live_stream: LiveStreamState,
    pub stream: StreamSettingsState,
    #[serde(default = "default_rendezvous_servers")]
    pub rendezvous_servers: Vec<String>,
    #[serde(default)]
    pub host_onboarding_allow_skip: bool,
    #[serde(default)]
    pub transfer_roots: Vec<serde_json::Value>,
    #[serde(default)]
    pub transfer_path: String,
    #[serde(default)]
    pub transfer_entries: Vec<serde_json::Value>,
    #[serde(default)]
    pub dismissed_announcements: Vec<String>,
    #[serde(default)]
    pub skipped_update_version: String,
}

impl AppleAppState {
    pub fn new(is_ios: bool) -> Self {
        let update_channel = if is_ios {
            "ios-client"
        } else if cfg!(target_arch = "aarch64") {
            "mac-arm64"
        } else {
            "mac-x64"
        };
        Self {
            is_ios,
            is_mac: !is_ios,
            update_channel: update_channel.into(),
            app_store: false,
            version: env!("CARGO_PKG_VERSION").into(),
            machine_name: "PiuLink Mac".into(),
            selected: None,
            busy: false,
            error: String::new(),
            modal: None,
            active_view: "home".into(),
            menu: None,
            settings_scope: "client".into(),
            settings_tab: "stream".into(),
            host_tab: "security".into(),
            theme: "dark".into(),
            transparent: true,
            reduced_motion: false,
            user_transparent: true,
            system_reduce_transparency: false,
            user_reduced_motion: false,
            system_reduced_motion: false,
            default_port: 48989,
            custom_port: None,
            input_address: None,
            input_revision: 0,
            selected_device_id: None,
            selected_display_id: None,
            awaiting_access: false,
            pairing_in_progress: false,
            connecting: false,
            p2p_connected: false,
            status: String::new(),
            form_error: None,
            toast: None,
            last_ssh_url: None,
            last_external_url: None,
            diagnostics_summary: "Rust Apple Core 运行正常".into(),
            logs_text: "PiuLink Rust Core ready.\n".into(),
            transfer_browser: None,
            engine_path: String::new(),
            prefs: BTreeMap::new(),
            devices: Vec::new(),
            discovered: Vec::new(),
            history: Vec::new(),
            prompt: None,
            routes: Vec::new(),
            displays: Vec::new(),
            apps_verified: true,
            apps_error: None,
            apps: vec![AppItem {
                name: "Desktop".into(),
                recent: true,
                favorite: false,
            }],
            updates: UpdatesState::default(),
            host_summary: HostSummaryState::default(),
            host_trusted: HostTrustedSnapshot::default(),
            host_settings: HostSettingsState::default(),
            live_stream: LiveStreamState::default(),
            stream: StreamSettingsState::default(),
            rendezvous_servers: default_rendezvous_servers(),
            host_onboarding_allow_skip: true,
            transfer_roots: Vec::new(),
            transfer_path: String::new(),
            transfer_entries: Vec::new(),
            dismissed_announcements: Vec::new(),
            skipped_update_version: String::new(),
        }
    }

    pub fn primary_rendezvous_server(&self) -> String {
        self.rendezvous_servers
            .first()
            .and_then(|s| normalize_rendezvous_server(s))
            .unwrap_or_else(|| DEFAULT_RENDEZVOUS_SERVERS[0].to_owned())
    }

    /// Synchronizes derived projection fields (`selected`, `routes`, `host_summary`, `host_trusted`)
    /// so `window.PiuLinkRender(state)` always gets 1:1 canonical Matte Glass state.
    pub fn sync_projections(&mut self) {
        if self.rendezvous_servers.is_empty() {
            self.rendezvous_servers = default_rendezvous_servers();
        }
        self.transparent = self.user_transparent && !self.system_reduce_transparency;
        self.reduced_motion = self.user_reduced_motion || self.system_reduced_motion;
        self.active_view = if self.modal.as_deref() == Some("settings") {
            if !self.app_store && self.settings_scope == "host" {
                "host".into()
            } else {
                "settings".into()
            }
        } else {
            "home".into()
        };
        for d in &mut self.devices {
            if d.host_name.is_empty() {
                d.host_name = d.name.clone();
            }
            d.name = if d.remark.is_empty() {
                d.host_name.clone()
            } else {
                d.remark.clone()
            };
        }
        for disp in &mut self.displays {
            disp.selected = Some(disp.id.as_str()) == self.selected_display_id.as_deref();
        }
        self.selected = self
            .selected_device_id
            .as_deref()
            .and_then(|id| self.devices.iter().find(|d| d.id == id))
            .cloned();
        self.routes = self
            .selected
            .as_ref()
            .map(|d| d.routes.clone())
            .unwrap_or_default();
        self.host_settings.allow_public_direct = self.host_settings.invite_enabled;
        self.host_settings.public_direct = self.host_settings.invite_enabled;
        self.host_settings.open_ssh_enabled = self.host_settings.open_ssh_running;
        self.host_settings.authorized_device_count = self.host_settings.authorized_devices.len();
        self.host_summary.running = self.host_settings.running;
        self.host_summary.invite_active = self.host_settings.invite_enabled;
        if self.host_summary.invite_link != self.host_settings.invite_link {
            self.host_summary.invite_link = self.host_settings.invite_link.clone();
            self.host_summary.invite_qr_size = 0;
            self.host_summary.invite_qr_path = None;
        }
        if self.host_summary.invite_active {
            if let Some(ref link) = self.host_summary.invite_link {
                if self.host_summary.invite_qr_path.is_none() || self.host_summary.invite_qr_size == 0 {
                    if let Ok((sz, path)) = crate::qr::encode_qr_svg_path(link) {
                        self.host_summary.invite_qr_size = sz;
                        self.host_summary.invite_qr_path = Some(path);
                    }
                }
            }
        } else {
            self.host_summary.invite_qr_size = 0;
            self.host_summary.invite_qr_path = None;
        }
        self.host_summary.active_session_peer = self.host_settings.active_session_peer.clone();
        self.host_summary.input_access_allowed = self.host_settings.input_access_allowed;
        self.host_summary.screen_access_allowed = self.host_settings.screen_access_allowed;
        self.host_summary.remote_code = self.host_settings.remote_code.clone();
        self.host_summary.temp_password = self.host_settings.temp_password.clone();
        self.host_summary.temp_password_rotation_mode =
            if self.host_settings.temp_password_rotation_mode.is_empty() {
                "afterUse".into()
            } else {
                self.host_settings.temp_password_rotation_mode.clone()
            };
        self.host_summary.temp_password_rotation_minutes =
            if self.host_settings.temp_password_rotation_minutes == 0 {
                30
            } else {
                self.host_settings.temp_password_rotation_minutes
            };
        self.host_summary.pending_approval_can_trust = false;
        if let Some(ref pending) = self.host_settings.pending_approval {
            self.host_summary.pending_approval = Some(pending.device_name.clone());
            self.host_summary.pending_approval_id = Some(pending.id.clone());
        } else {
            self.host_summary.pending_approval = None;
            self.host_summary.pending_approval_id = None;
        }
        self.host_trusted.trusted = self
            .host_settings
            .authorized_devices
            .iter()
            .filter(|d| d.trusted)
            .map(|d| TrustedDeviceItem {
                name: d.name.clone(),
                fingerprint: d.fingerprint.clone(),
                created_at: None,
            })
            .collect();
        self.host_trusted.paired = self
            .host_settings
            .authorized_devices
            .iter()
            .map(|d| PairedDeviceItem {
                id: d.id.clone(),
                name: d.name.clone(),
                enabled: d.enabled,
                trusted: d.trusted,
            })
            .collect();
    }
}

/// Extracts `(host_key_sha256_upper, host_uuid)` from a 2-part or 5-part PiuLink invite URL.
pub fn extract_invite_host_pin_and_id(link: &str) -> (Option<String>, Option<String>) {
    let trimmed = link.trim();
    let Some((_, fragment)) = trimmed.split_once("join#").or_else(|| trimmed.split_once('#'))
    else {
        return (None, None);
    };
    let parts: Vec<&str> = fragment.splitn(5, '.').collect();
    if parts.len() != 2 && parts.len() != 5 {
        return (None, None);
    }
    let host_id = uuid::Uuid::parse_str(parts[1].trim())
        .ok()
        .map(|u| u.hyphenated().to_string());
    if host_id.is_none() {
        return (None, None);
    }
    let pin = if parts.len() == 5 {
        let p = parts[2].trim();
        (p.len() == 64 && p.bytes().all(|b| b.is_ascii_hexdigit())).then(|| p.to_ascii_uppercase())
    } else {
        None
    };
    (pin, host_id)
}

#[cfg(test)]
mod invite_pin_tests {
    use super::extract_invite_host_pin_and_id;

    #[test]
    fn extracts_host_pin_and_id_from_five_part_and_two_part_invites() {
        let room = "0123456789abcdef".repeat(4);
        let host_id = "11111111-2222-4333-8444-555555555555";
        let host_key = "ab".repeat(32);
        let secret = "cd".repeat(32);
        let link5 = format!("https://47.93.41.226:8443/piulink/join#{room}.{host_id}.{host_key}.{secret}.");
        let (pin, id) = extract_invite_host_pin_and_id(&link5);
        assert_eq!(pin.as_deref(), Some("AB".repeat(32).as_str()));
        assert_eq!(id.as_deref(), Some(host_id));

        let link2 = format!("https://47.93.41.226:8443/piulink/join#{room}.{host_id}");
        let (pin2, id2) = extract_invite_host_pin_and_id(&link2);
        assert_eq!(pin2, None);
        assert_eq!(id2.as_deref(), Some(host_id));

        assert_eq!(extract_invite_host_pin_and_id("192.168.1.50:48989"), (None, None));
    }

    #[test]
    fn semver_and_direct_update_check_json_parse_correctly() {
        use super::{is_newer_semver, parse_direct_update_check_json};

        assert!(is_newer_semver("0.7.9", "0.7.8"));
        assert!(is_newer_semver("v0.7.9", "0.7.3"));
        assert!(!is_newer_semver("0.7.9", "0.7.9"));
        assert!(!is_newer_semver("0.7.3", "0.7.9"));
        assert!(!is_newer_semver("0.7.9", ""));
        // Strict 3-part major.minor.patch matching tunnel/src/updates.rs.
        assert!(!is_newer_semver("0.8", "0.7.9"));
        assert!(!is_newer_semver("0.8.0-beta.1", "0.7.9"));
        assert!(!is_newer_semver("0.08.0", "0.7.9"));
        assert!(!is_newer_semver("0.8.0.1", "0.7.9"));

        assert_eq!(parse_direct_update_check_json("null\n", "0.7.9").unwrap(), None);
        assert_eq!(parse_direct_update_check_json("", "0.7.9").unwrap(), None);

        let newer_json = r#"{"version":"0.7.9","tag":"v0.7.9","name":"PiuLink-v0.7.9-macos-arm64-unsigned.zip","sha256":"abc123"}"#;
        let rel = parse_direct_update_check_json(newer_json, "0.7.8")
            .unwrap()
            .expect("should detect newer release");
        assert_eq!(rel.version, "0.7.9");
        assert_eq!(rel.tag, "v0.7.9");
        assert_eq!(rel.sha256, "abc123");

        // Same or older version must not be offered as an update.
        assert_eq!(parse_direct_update_check_json(newer_json, "0.7.9").unwrap(), None);
        assert_eq!(parse_direct_update_check_json(newer_json, "0.8.0").unwrap(), None);
    }

    #[test]
    fn dns_sd_and_arp_parsers_handle_escapes_rmv_and_lan_hosts() {
        use super::{
            parse_arp_an_lan_ipv4s, parse_dns_sd_addr_ips, parse_dns_sd_browse_instances,
            parse_dns_sd_lookup_targets, unescape_dns_sd_label,
        };
        use std::net::{IpAddr, Ipv4Addr};

        assert_eq!(unescape_dns_sd_label(r"Alice\032MacBook\.Pro"), "Alice MacBook.Pro");

        let browse = "\
Browsing for _nvstream._tcp.local.
Timestamp     A/R    Flags  if Domain               Service Type         Instance Name
12:00:00.001  Add        2   6 local.               _nvstream._tcp.      Win\\032Desktop
12:00:00.002  Add        2   6 local.               _nvstream._tcp.      StaleBox
12:00:00.003  Rmv        0   6 local.               _nvstream._tcp.      StaleBox
";
        assert_eq!(parse_dns_sd_browse_instances(browse), vec!["Win Desktop"]);

        let lookup = "\
Lookup Win Desktop._nvstream._tcp.local
12:00:00.100  Win\\032Desktop._nvstream._tcp.local. can be reached at WIN-PC.local.:48989 (interface 6)
";
        assert_eq!(
            parse_dns_sd_lookup_targets(lookup),
            vec![("WIN-PC.local".to_owned(), 48989)]
        );

        let addr_out = "\
Timestamp     A/R    Flags if Hostname                               Address                                      TTL
12:00:00.200  Add 40000002  6 WIN-PC.local.                          fe80::1%en0                                  120
12:00:00.201  Add        2  6 WIN-PC.local.                          192.168.1.42                                 120
";
        let ips = parse_dns_sd_addr_ips(addr_out);
        assert_eq!(ips[0], IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)));

        let arp = "\
? (192.168.1.1) at aa:bb:cc:dd:ee:01 on en0 ifscope [ethernet]
? (192.168.1.42) at aa:bb:cc:dd:ee:02 on en0 ifscope [ethernet]
? (192.168.1.99) at (incomplete) on en0 ifscope [ethernet]
? (192.168.1.255) at ff:ff:ff:ff:ff:ff on en0 ifscope [ethernet]
? (224.0.0.251) at 1:0:5e:0:0:fb on en0 ifscope permanent [ethernet]
? (198.18.0.1) at aa:bb:cc:dd:ee:03 on utun3 [ethernet]
";
        assert_eq!(
            parse_arp_an_lan_ipv4s(arp),
            vec![Ipv4Addr::new(192, 168, 1, 1), Ipv4Addr::new(192, 168, 1, 42)]
        );
    }

    #[test]
    fn key_mapping_preset_and_custom_rules_resolve_and_format_spec() {
        use super::{
            format_spec, is_likely_macos_host, resolve_effective_rules, KeyMapPreset,
            KeyMappingRule,
        };

        assert!(!is_likely_macos_host("WIN-DESKTOP", "Office PC"));
        assert!(!is_likely_macos_host("atipiu-home", "Linux Box"));
        assert!(is_likely_macos_host("Mac-mini.local", "Mac mini"));
        assert!(is_likely_macos_host("Alice-MacBook-Pro", "Work"));
        assert!(!super::is_likely_macos_host_with_os(Some("windows"), "Mac-mini.local", "Mac mini"));
        assert!(!super::is_likely_macos_host_with_os(Some("Linux"), "MacBook-Pro", "Work"));
        assert!(super::is_likely_macos_host_with_os(Some("macOS 15.3"), "WIN-DESKTOP", "Office PC"));
        assert!(super::is_likely_macos_host_with_os(None, "Mac-mini.local", "Mac mini"));

        // AutoCrossOs against Windows/Linux (cross_macos = true) + CapsLock -> Ctrl(L)
        let rules = resolve_effective_rules(
            KeyMapPreset::parse("auto_cross_os"),
            true,
            &[KeyMappingRule { from: 20, to: 162 }],
        );
        let spec = format_spec(&rules);
        assert!(spec.contains("20=162"));
        assert!(spec.contains("91=162"));
        assert!(spec.contains("162=91"));
        assert!(spec.contains("92=163"));
        assert!(spec.contains("163=92"));

        // AutoCrossOs against macOS host (cross_macos = false) only keeps custom rules.
        let mac_rules = resolve_effective_rules(
            KeyMapPreset::AutoCrossOs,
            false,
            &[KeyMappingRule { from: 65, to: 66 }, KeyMappingRule { from: 66, to: 65 }],
        );
        assert_eq!(format_spec(&mac_rules), "65=66,66=65");
    }
}
