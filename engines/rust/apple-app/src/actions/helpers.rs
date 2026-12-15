use super::{AppleAppController, DispatchResult};
use crate::state::{
    default_rendezvous_servers, invite_join_url, normalize_rendezvous_server_list,
    normalize_rendezvous_server_list_strict, parse_rendezvous_servers_strict, DeviceEntry,
};
use serde_json::Value;
use std::net::IpAddr;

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

    #[allow(dead_code)]
    pub(super) fn selected_device(&self) -> Option<&DeviceEntry> {
        let id = self.state.selected_device_id.as_deref()?;
        self.state.devices.iter().find(|d| d.id == id)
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
                if f == 0 || f > 240 {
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
