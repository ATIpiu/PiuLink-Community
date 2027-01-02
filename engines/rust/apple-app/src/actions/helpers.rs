use super::{AppleAppController, DispatchResult};
use crate::state::{
    default_rendezvous_servers, invite_join_url, normalize_rendezvous_server_list,
    normalize_rendezvous_server_list_strict, parse_rendezvous_servers_strict, DeviceEntry,
    RouteEntry,
};
use serde_json::Value;
use std::net::IpAddr;
use uuid::Uuid;

impl AppleAppController {
    pub fn host_port_valid(port: u16) -> bool {
        if !(1029..=65514).contains(&port) {
            return false;
        }
        let https = port - 5;
        let rtsp = port + 21;
        let is_svc = |p: u16| (48011..=48013).contains(&p);
        !is_svc(port) && !is_svc(https) && !is_svc(rtsp)
    }

    pub fn format_manual_address(address: &str, port: &str) -> String {
        let addr = address.trim();
        let port = port.trim();
        if addr.is_empty() || port.is_empty() || addr.contains("://") {
            return addr.to_owned();
        }
        if addr.starts_with('[') && addr.ends_with(']') {
            return format!("{addr}:{port}");
        }
        if addr.find(':') != addr.rfind(':') && !addr.contains('[') {
            return format!("[{addr}]:{port}");
        }
        if !addr.contains(':') {
            return format!("{addr}:{port}");
        }
        addr.to_owned()
    }

    pub fn valid_invite_url(raw: &str) -> bool {
        let trimmed = raw.trim();
        let Some((before_frag, frag)) = trimmed.split_once('#') else {
            return false;
        };
        if frag.is_empty() || frag.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return false;
        }
        let Some((scheme, rest)) = before_frag.split_once("://") else {
            return false;
        };
        if !scheme.eq_ignore_ascii_case("https") {
            return false;
        }
        let Some((authority, path)) = rest.split_once('/') else {
            return false;
        };
        !authority.is_empty()
            && !authority.contains('@')
            && !rest.contains('?')
            && !authority.chars().any(|c| c.is_control() || c.is_whitespace())
            && path == "piulink/join"
    }

    pub fn format_ssh_url(address: &str) -> Option<String> {
        let trimmed = address.trim();
        if trimmed.is_empty() || trimmed.contains("://") {
            return None;
        }
        let host_only = if trimmed.starts_with('[') {
            let close = trimmed.find(']')?;
            let after = &trimmed[close + 1..];
            if !after.is_empty() {
                let port_str = after.strip_prefix(':')?;
                if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
            }
            &trimmed[1..close]
        } else if let Some((h, p)) = trimmed.split_once(':') {
            if p.contains(':') {
                // Bare IPv6 literal without brackets
                trimmed
            } else {
                if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                h
            }
        } else {
            trimmed
        };
        let bare = host_only.split('%').next().unwrap_or(host_only).trim();
        if bare.is_empty()
            || bare.eq_ignore_ascii_case("localhost")
            || bare
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '?' | '#' | '@'))
        {
            return None;
        }
        if let Ok(ip) = bare.parse::<IpAddr>() {
            if ip.is_loopback() {
                return None;
            }
            return Some(match ip {
                IpAddr::V6(_) => format!("ssh://[{bare}]"),
                IpAddr::V4(_) => format!("ssh://{bare}"),
            });
        }
        if bare.contains(':') {
            return None;
        }
        Some(format!("ssh://{bare}"))
    }

    pub(super) fn selected_device(&self) -> Option<&DeviceEntry> {
        let id = self.state.selected_device_id.as_deref()?;
        self.state.devices.iter().find(|d| d.id == id)
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(super) fn effective_stream_for(&self, device_id: &str) -> crate::state::StreamSettingsState {
        self.state
            .devices
            .iter()
            .find(|d| d.id == device_id)
            .and_then(|d| d.stream_override.clone())
            .unwrap_or_else(|| self.state.stream.clone())
    }

    pub(super) fn selected_device_mut(&mut self) -> Option<&mut DeviceEntry> {
        let id = self.state.selected_device_id.clone()?;
        self.state.devices.iter_mut().find(|d| d.id == id)
    }

    pub(super) fn device_by_id_or_selected(&self, payload: &Value) -> Option<&DeviceEntry> {
        let id = payload
            .get("id")
            .or_else(|| payload.get("hostId"))
            .or_else(|| payload.get("uuid"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .or(self.state.selected_device_id.as_deref())?;
        self.state
            .devices
            .iter()
            .find(|d| d.id.eq_ignore_ascii_case(id))
    }

    pub(super) fn device_by_id_or_selected_mut(&mut self, payload: &Value) -> Option<&mut DeviceEntry> {
        let id = payload
            .get("id")
            .or_else(|| payload.get("hostId"))
            .or_else(|| payload.get("uuid"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| self.state.selected_device_id.clone())?;
        self.state
            .devices
            .iter_mut()
            .find(|d| d.id.eq_ignore_ascii_case(&id))
    }

    pub(super) fn invite_host_id(raw: &str) -> Option<&str> {
        let (_, frag) = raw.trim().split_once('#')?;
        let host_id = frag.split('.').nth(1)?;
        Uuid::parse_str(host_id).ok()?;
        Some(host_id)
    }

    pub(super) fn upsert_saved_device(
        &mut self,
        incoming_id: Option<&str>,
        display: String,
        formatted: String,
        is_invite: bool,
    ) -> String {
        let invite_hid = if is_invite {
            Self::invite_host_id(&formatted)
        } else {
            None
        };
        let candidate_id = incoming_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(invite_hid);

        // Pass 1: match by strong host identity (UUID / hostId) first.
        // Pass 2: only when no explicit candidate_id is provided, match by exact saved
        // address/invite_link/route. Never fold distinct devices by display/host name.
        let matched_idx = candidate_id
            .and_then(|hid| {
                self.state
                    .devices
                    .iter()
                    .position(|d| d.id.eq_ignore_ascii_case(hid))
            })
            .or_else(|| {
                if candidate_id.is_some() {
                    return None;
                }
                self.state.devices.iter().position(|d| {
                    d.address.eq_ignore_ascii_case(&formatted)
                        || (is_invite
                            && d.invite_link
                                .as_deref()
                                .is_some_and(|link| link == formatted))
                        || d.routes
                            .iter()
                            .any(|r| r.address.eq_ignore_ascii_case(&formatted))
                })
            });

        if let Some(idx) = matched_idx {
            let existing = &mut self.state.devices[idx];
            if is_invite {
                existing.invite = true;
                existing.invite_link = Some(formatted.clone());
                if existing.address.trim().is_empty() {
                    existing.address = formatted.clone();
                }
            } else {
                existing.address = formatted.clone();
            }
            if !display.is_empty() && display != "新主机" && existing.remark.is_empty() {
                existing.host_name = display.clone();
                existing.name = display;
            }
            if !existing
                .routes
                .iter()
                .any(|r| r.address.eq_ignore_ascii_case(&formatted))
            {
                existing.routes.push(RouteEntry {
                    id: if is_invite { "p2p".into() } else { "direct".into() },
                    label: if is_invite { "P2P 邀请".into() } else { "直连".into() },
                    address: formatted,
                    detail: if is_invite {
                        "邀请链接".into()
                    } else {
                        "保存的地址".into()
                    },
                    active: !is_invite || existing.routes.is_empty(),
                    invite: is_invite,
                    use_p2p: is_invite,
                });
            }
            existing.recent = true;
            return existing.id.clone();
        }

        let id = candidate_id
            .map(str::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let device = DeviceEntry {
            id: id.clone(),
            name: display.clone(),
            host_name: display,
            remark: String::new(),
            address: formatted.clone(),
            favorite: false,
            paired: false,
            recent: true,
            authorization_required: false,
            invite: is_invite,
            can_disconnect_p2p: false,
            mac_address: None,
            invite_link: is_invite.then_some(formatted),
            access_marker: false,
            preferred_route_id: None,
            routes: Vec::new(),
            history: Vec::new(),
            apps: vec!["Desktop".into()],
            stream_override: None,
        };
        self.state.devices.push(device);
        id
    }

    pub(super) fn valid_host_password(pwd: &str) -> bool {
        let count = pwd.chars().count();
        (8..=128).contains(&count)
            && !pwd.chars().all(char::is_whitespace)
            && !pwd.chars().any(char::is_control)
    }

    pub(super) fn strip_device_prefix(raw: &str) -> &str {
        raw.strip_prefix("paired:")
            .or_else(|| raw.strip_prefix("trusted:"))
            .unwrap_or(raw)
    }

    pub fn parse_mac_bytes(mac: &str) -> Option<[u8; 6]> {
        let parts: Vec<&str> = mac
            .trim()
            .split(|c| c == ':' || c == '-')
            .filter(|s| !s.is_empty())
            .collect();
        if parts.len() != 6 {
            return None;
        }
        let mut out = [0u8; 6];
        for (i, part) in parts.iter().enumerate() {
            out[i] = u8::from_str_radix(part, 16).ok()?;
        }
        if out.iter().all(|&b| b == 0) {
            return None;
        }
        Some(out)
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn send_wol_magic_packet(mac: &str) -> Result<(), String> {
        let bytes = Self::parse_mac_bytes(mac).ok_or_else(|| "MAC 地址格式无效。".to_owned())?;
        let mut packet = [0u8; 102];
        packet[..6].fill(0xFF);
        for i in 0..16 {
            packet[6 + i * 6..6 + (i + 1) * 6].copy_from_slice(&bytes);
        }
        let sock = std::net::UdpSocket::bind("0.0.0.0:0")
            .map_err(|e| format!("无法创建唤醒套接字：{e}"))?;
        sock.set_broadcast(true)
            .map_err(|e| format!("无法启用广播权限：{e}"))?;
        sock.send_to(&packet, "255.255.255.255:9")
            .map_err(|e| format!("发送唤醒包失败：{e}"))?;
        Ok(())
    }

    pub(super) const MAX_STREAM_FPS: u32 = 360;

    pub(super) fn parse_live_mode(spec: &str) -> Option<(u32, u32, Option<u32>)> {
        let mut parts = spec.trim().split(['x', 'X', '@']);
        let w: u32 = parts.next()?.trim().parse().ok()?;
        let h: u32 = parts.next()?.trim().parse().ok()?;
        if w == 0 || h == 0 || w > 8192 || h > 8192 {
            return None;
        }
        let fps = match parts.next() {
            Some(raw) => {
                let f: u32 = raw.trim().parse().ok()?;
                if f == 0 || f > Self::MAX_STREAM_FPS {
                    return None;
                }
                Some(f)
            }
            None => None,
        };
        if parts.next().is_some() {
            return None;
        }
        Some((w, h, fps))
    }

    fn parse_rendezvous_raw_input(raw: &str) -> Result<Vec<String>, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("official")
            || trimmed.eq_ignore_ascii_case("default")
        {
            return Ok(default_rendezvous_servers());
        }
        let parsed = parse_rendezvous_servers_strict(trimmed);
        if parsed.is_empty() {
            return Err(
                "未检测到有效的 https:// 打洞服务器地址，请检查格式（如 https://host:8443/piulink/）。"
                    .to_owned(),
            );
        }
        Ok(parsed)
    }

    fn extract_rendezvous_servers_payload(payload: &Value) -> Result<Vec<String>, String> {
        if let Some(val) = payload.get("servers") {
            if let Some(s) = val.as_str() {
                return Self::parse_rendezvous_raw_input(s);
            }
            if let Some(arr) = val.as_array() {
                let items: Vec<String> = arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect();
                if items.is_empty()
                    || (items.len() == 1
                        && (items[0].eq_ignore_ascii_case("official")
                            || items[0].eq_ignore_ascii_case("default")))
                {
                    return Ok(default_rendezvous_servers());
                }
                let parsed = normalize_rendezvous_server_list_strict(&items);
                if parsed.is_empty() {
                    return Err(
                        "未检测到有效的 https:// 打洞服务器地址，请检查格式（如 https://host:8443/piulink/）。"
                            .to_owned(),
                    );
                }
                return Ok(parsed);
            }
        }
        if let Some(s) = payload
            .get("raw")
            .or_else(|| payload.get("value"))
            .and_then(Value::as_str)
        {
            return Self::parse_rendezvous_raw_input(s);
        }
        Ok(default_rendezvous_servers())
    }

    pub(super) fn handle_save_rendezvous_servers(&mut self, action: &str, payload: &Value) -> DispatchResult {
        match Self::extract_rendezvous_servers_payload(payload) {
            Ok(servers) => self.apply_rendezvous_servers_action(action, servers, false),
            Err(err) => {
                self.state.form_error = Some(err.clone());
                self.state.toast = Some(err.clone());
                DispatchResult::err(action, err)
            }
        }
    }

    pub(super) fn apply_rendezvous_servers_action(
        &mut self,
        action: &str,
        servers: Vec<String>,
        reset: bool,
    ) -> DispatchResult {
        let normalized = normalize_rendezvous_server_list(&servers);
        self.state.rendezvous_servers = normalized.clone();
        #[cfg(target_os = "macos")]
        if let Some(ref mut rt) = self.mac_rt {
            if let Err(err) = rt.apply_rendezvous_servers(&mut self.state) {
                self.state.form_error = Some(err.clone());
                self.state.toast = Some(err.clone());
                return DispatchResult::err(action, err);
            }
        }
        #[cfg(target_os = "macos")]
        let handled_by_rt = self.mac_rt.is_some();
        #[cfg(not(target_os = "macos"))]
        let handled_by_rt = false;
        if !handled_by_rt && self.state.host_settings.invite_enabled {
            if let Some(ref existing) = self.state.host_settings.invite_link {
                if let Some((_, frag)) = existing.split_once('#') {
                    self.state.host_settings.invite_link =
                        Some(invite_join_url(&normalized[0], frag));
                }
            }
        }
        let msg = if reset {
            format!(
                "已恢复默认打洞服务器（共 {} 个，并发优先取最快）。",
                normalized.len()
            )
        } else {
            format!(
                "已保存打洞服务器配置（共 {} 个，并发优先取最快）。",
                normalized.len()
            )
        };
        self.state.status = msg.clone();
        self.state.toast = Some(msg.clone());
        DispatchResult::ok(action, msg)
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const DEFAULT_MAC_DIAGNOSTICS_ENDPOINTS: [&str; 3] = [
    "https://piulink.atipiu.org:8443/piulink/v1/diagnostics",
    "https://atipiu.org:8443/piulink/v1/diagnostics",
    "https://47.93.41.226:8443/piulink/v1/diagnostics",
];

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MAX_DIAG_UPLOAD_BYTES: usize = 32 * 1024;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MAX_DIAG_EVENTS: usize = 64;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn normalize_diag_semver(raw: &str) -> String {
    let mut v = raw.trim();
    v = v
        .strip_prefix('v')
        .or_else(|| v.strip_prefix('V'))
        .unwrap_or(v);
    if let Some(idx) = v.find(['-', '+']) {
        if idx > 0 {
            v = &v[..idx];
        }
    }
    let parts: Vec<&str> = v.split('.').collect();
    let valid = parts.len() == 3
        && (1..=4).contains(&parts[0].len())
        && (1..=4).contains(&parts[1].len())
        && (1..=5).contains(&parts[2].len())
        && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()));
    if valid {
        v.to_owned()
    } else {
        env!("CARGO_PKG_VERSION").to_owned()
    }
}

/// Parses a 20-character hexadecimal diagnostic receipt from plain text or JSON response body.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn parse_diagnostics_receipt(raw_body: &str) -> Result<String, String> {
    let trimmed = raw_body.trim();
    let is_valid = |s: &str| s.len() == 20 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if is_valid(trimmed) {
        return Ok(trimmed.to_ascii_lowercase());
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        for key in ["receipt", "id"] {
            if let Some(candidate) = val.get(key).and_then(Value::as_str).map(str::trim) {
                if is_valid(candidate) {
                    return Ok(candidate.to_ascii_lowercase());
                }
            }
        }
    }
    Err("诊断服务器未返回有效的 20 位回执编号".to_owned())
}

/// Returns true when an HTTP response status from `/piulink/v1/diagnostics` is a definitive
/// client-side contract or rate-limit rejection (4xx) that must NOT be retried across fallback endpoints.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn is_non_retryable_diagnostics_http_status(status_code: u16) -> bool {
    (400..500).contains(&status_code)
}

fn align_launch_dimensions(w: u32, h: u32) -> Option<(u32, u32)> {
    if w < 320 || h < 240 {
        return None;
    }
    let even_w = (w.min(8192)) & !1;
    let even_h = (h.min(8192)) & !1;
    (even_w >= 320 && even_h >= 240).then_some((even_w, even_h))
}

/// Resolves symbolic resolution presets (`match_host`, `match_client`, `720p`..`4k`) or numeric `WxH`
/// into an even `(width, height)` pair accepted by `PiuLinkStream --resolution WxH`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn resolve_effective_launch_resolution(
    raw_resolution: &str,
    host_display_size: Option<(u32, u32)>,
    client_display_size: Option<(u32, u32)>,
) -> (u32, u32) {
    let trimmed = raw_resolution.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("match_host")
        || trimmed.eq_ignore_ascii_case("host")
    {
        return host_display_size
            .and_then(|(w, h)| align_launch_dimensions(w, h))
            .unwrap_or((1920, 1080));
    }
    if trimmed.eq_ignore_ascii_case("match_client") || trimmed.eq_ignore_ascii_case("client") {
        return client_display_size
            .and_then(|(w, h)| align_launch_dimensions(w, h))
            .or_else(|| host_display_size.and_then(|(w, h)| align_launch_dimensions(w, h)))
            .unwrap_or((1920, 1080));
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "720p" => return (1280, 720),
        "1080p" => return (1920, 1080),
        "1440p" | "2k" => return (2560, 1440),
        "2160p" | "4k" => return (3840, 2160),
        _ => {}
    }
    trimmed
        .split_once('x')
        .or_else(|| trimmed.split_once('X'))
        .or_else(|| trimmed.split_once('×'))
        .and_then(|(w, h)| {
            let pw = w.trim().parse::<u32>().ok()?;
            let ph = h.trim().parse::<u32>().ok()?;
            align_launch_dimensions(pw, ph)
        })
        .unwrap_or((1920, 1080))
}

/// Falls back from `av1` to `hevc` when the requested mode exceeds SVT-AV1 real-time bounds
/// (`>3840x2160` landscape / `>2160x3840` portrait, `>120` FPS, HDR, or YUV 4:4:4).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn resolve_effective_launch_codec(
    raw_codec: &str,
    width: u32,
    height: u32,
    fps: u32,
    hdr: bool,
    yuv444: bool,
) -> String {
    let trimmed = raw_codec.trim();
    if trimmed.eq_ignore_ascii_case("av1") {
        let av1_dims_ok = (width <= 3840 && height <= 2160) || (width <= 2160 && height <= 3840);
        if hdr || yuv444 || fps > 120 || !av1_dims_ok {
            return "hevc".to_owned();
        }
    }
    trimmed.to_owned()
}

/// Builds a redacted `/piulink/v1/diagnostics` JSON payload for macOS, bounded to `MAX_DIAG_UPLOAD_BYTES`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn build_mac_diagnostics_upload_payload(
    now_sec: u64,
    version: &str,
    description: &str,
    summary_detail: &str,
    redacted_log_lines: &[String],
) -> String {
    let valid_time = now_sec.clamp(946_684_800, 4_102_444_800);
    let clean_ver = normalize_diag_semver(version);
    let clean_desc: String = description
        .trim()
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .take(500)
        .collect();
    let clean_summary: String = summary_detail
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(240)
        .collect();

    let mut events = vec![serde_json::json!({
        "time": valid_time,
        "code": "diag.snapshot",
        "level": "info",
        "detail": clean_summary,
    })];

    let tail_start = redacted_log_lines.len().saturating_sub(MAX_DIAG_EVENTS - 1);
    for line in &redacted_log_lines[tail_start..] {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let level = if lower.contains("error") || lower.contains("panic") || lower.contains("fatal") {
            "error"
        } else if lower.contains("warn") || lower.contains("fail") || lower.contains("timeout") {
            "warning"
        } else {
            "info"
        };
        let detail: String = trimmed.chars().filter(|c| !c.is_control()).take(240).collect();
        events.push(serde_json::json!({
            "time": valid_time,
            "code": "host.log",
            "level": level,
            "detail": detail,
        }));
    }

    loop {
        let payload = serde_json::json!({
            "schema": 1,
            "platform": "macos-client",
            "version": clean_ver,
            "description": if clean_desc.is_empty() { "macos-app-upload" } else { clean_desc.as_str() },
            "events": events,
        });
        let encoded = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
        if encoded.len() <= MAX_DIAG_UPLOAD_BYTES || events.len() <= 1 {
            return encoded;
        }
        // Drop oldest log event (keeping index 0 snapshot) to stay under the 32 KiB server limit.
        events.remove(1);
    }
}

#[cfg(test)]
mod dedup_tests {
    use super::{
        build_mac_diagnostics_upload_payload, is_non_retryable_diagnostics_http_status,
        normalize_diag_semver, parse_diagnostics_receipt, resolve_effective_launch_codec,
        resolve_effective_launch_resolution, AppleAppController, MAX_DIAG_UPLOAD_BYTES,
    };

    #[test]
    fn launch_resolution_and_codec_resolve_match_host_and_av1_limits() {
        assert_eq!(
            resolve_effective_launch_resolution("match_host", Some((2560, 1600)), Some((1920, 1080))),
            (2560, 1600)
        );
        assert_eq!(
            resolve_effective_launch_resolution("match_host", None, Some((3024, 1964))),
            (1920, 1080)
        );
        assert_eq!(
            resolve_effective_launch_resolution("match_client", Some((2560, 1440)), Some((3025, 1965))),
            (3024, 1964)
        );
        assert_eq!(
            resolve_effective_launch_resolution("3840x2160", Some((1920, 1080)), None),
            (3840, 2160)
        );
        assert_eq!(
            resolve_effective_launch_codec("av1", 5120, 2880, 60, false, false),
            "hevc"
        );
        assert_eq!(
            resolve_effective_launch_codec("av1", 1920, 1080, 144, false, false),
            "hevc"
        );
        assert_eq!(
            resolve_effective_launch_codec("av1", 3840, 2160, 120, false, false),
            "av1"
        );
        assert!(is_non_retryable_diagnostics_http_status(400));
        assert!(is_non_retryable_diagnostics_http_status(429));
        assert!(!is_non_retryable_diagnostics_http_status(502));
        assert!(!is_non_retryable_diagnostics_http_status(0));
    }

    #[test]
    fn diagnostics_receipt_parser_accepts_plain_and_json_20_char_hex() {
        assert_eq!(
            parse_diagnostics_receipt("0123456789ABCDEF0123\n").unwrap(),
            "0123456789abcdef0123"
        );
        assert_eq!(
            parse_diagnostics_receipt(r#"{"receipt":"deadbeef001122334455"}"#).unwrap(),
            "deadbeef001122334455"
        );
        assert_eq!(
            parse_diagnostics_receipt(r#"{"id":"aabbccddeeff00112233"}"#).unwrap(),
            "aabbccddeeff00112233"
        );
        assert!(parse_diagnostics_receipt("too-short").is_err());
        assert!(parse_diagnostics_receipt("zzzzzzzzzzzzzzzzzzzz").is_err());
    }

    #[test]
    fn mac_diagnostics_payload_enforces_schema_and_size_limit() {
        assert_eq!(normalize_diag_semver("v0.7.13-beta.1"), "0.7.13");
        let many_logs: Vec<String> = (0..120)
            .map(|i| format!("WARN line {i}: {}", "x".repeat(300)))
            .collect();
        let json_str = build_mac_diagnostics_upload_payload(
            1_700_000_000,
            "v0.7.13",
            "macOS HEVC decode check",
            "host=running port=48989",
            &many_logs,
        );
        assert!(json_str.len() <= MAX_DIAG_UPLOAD_BYTES);
        let parsed: serde_json::Value = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed["schema"], 1);
        assert_eq!(parsed["platform"], "macos-client");
        assert_eq!(parsed["version"], "0.7.13");
        let events = parsed["events"].as_array().unwrap();
        assert!((1..=96).contains(&events.len()));
        assert_eq!(events[0]["code"], "diag.snapshot");
        for ev in &events[1..] {
            assert_eq!(ev["code"], "host.log");
        }
    }

    #[test]
    fn upsert_saved_device_keeps_same_name_distinct_hosts_separate() {
        let mut app = AppleAppController::new(false);
        app.state.devices.clear();
        let id_a = app.upsert_saved_device(
            Some("11111111-1111-1111-1111-111111111111"),
            "Office-PC".into(),
            "192.168.1.10".into(),
            false,
        );
        let id_b = app.upsert_saved_device(
            Some("22222222-2222-2222-2222-222222222222"),
            "Office-PC".into(),
            "192.168.1.20".into(),
            false,
        );
        assert_ne!(id_a, id_b);
        assert_eq!(app.state.devices.len(), 2);

        // Updating by exact strong ID updates the matching record without touching the other.
        let id_b_again = app.upsert_saved_device(
            Some("22222222-2222-2222-2222-222222222222"),
            "Office-PC".into(),
            "192.168.1.21".into(),
            false,
        );
        assert_eq!(id_b_again, id_b);
        assert_eq!(app.state.devices.len(), 2);
        assert_eq!(app.state.devices[0].address, "192.168.1.10");
        assert_eq!(app.state.devices[1].address, "192.168.1.21");
    }

    #[test]
    fn upsert_saved_device_without_id_does_not_merge_distinct_ip_same_name() {
        let mut app = AppleAppController::new(false);
        app.state.devices.clear();
        let id_a = app.upsert_saved_device(None, "Studio-Mac".into(), "192.168.1.30".into(), false);
        let id_b = app.upsert_saved_device(None, "Studio-Mac".into(), "192.168.1.31".into(), false);
        assert_ne!(id_a, id_b);
        assert_eq!(app.state.devices.len(), 2);
    }
}
