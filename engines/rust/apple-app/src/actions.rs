use crate::state::{
    default_rendezvous_servers, invite_join_url, normalize_rendezvous_server_list,
    normalize_rendezvous_server_list_strict, parse_rendezvous_servers_strict, AppleAppState,
    DeviceEntry, HistoryItem, LiveOutput, MenuPosition, RouteEntry, VirtualDisplayEntry,
};
use piulink_client_core::Endpoint;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::net::IpAddr;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DispatchResult {
    pub ok: bool,
    pub action: String,
    pub message: String,
    pub requires_password_verification: bool,
    pub ssh_url: Option<String>,
    pub external_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_guide: Option<String>,
}

impl DispatchResult {
    fn ok(action: &str, message: impl Into<String>) -> Self {
        Self {
            ok: true,
            action: action.to_owned(),
            message: message.into(),
            requires_password_verification: false,
            ssh_url: None,
            external_url: None,
            permission_guide: None,
        }
    }

    fn err(action: &str, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            action: action.to_owned(),
            message: message.into(),
            requires_password_verification: false,
            ssh_url: None,
            external_url: None,
            permission_guide: None,
        }
    }
}

pub struct AppleAppController {
    pub state: AppleAppState,
    #[cfg(target_os = "macos")]
    mac_rt: Option<crate::mac_runtime::MacRuntime>,
}

impl AppleAppController {
    pub fn new(is_ios: bool) -> Self {
        #[allow(unused_mut)]
        let mut state = AppleAppState::new(is_ios);
        #[cfg(target_os = "macos")]
        let mac_rt = if !is_ios && crate::mac_runtime::is_enabled() {
            let mut rt = crate::mac_runtime::MacRuntime::new();
            rt.init_state(&mut state);
            state.sync_projections();
            Some(rt)
        } else {
            None
        };
        Self {
            state,
            #[cfg(target_os = "macos")]
            mac_rt,
        }
    }

    pub fn poll_background_updates(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        if let Some(ref rt) = self.mac_rt {
            if rt.poll_dirty() {
                rt.sync_from_shared(&mut self.state);
                self.state.sync_projections();
                return true;
            }
        }
        false
    }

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

    fn invite_host_id(raw: &str) -> Option<&str> {
        let (_, frag) = raw.trim().split_once('#')?;
        let host_id = frag.split('.').nth(1)?;
        Uuid::parse_str(host_id).ok()?;
        Some(host_id)
    }

    fn upsert_saved_device(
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

        if let Some(existing) = self.state.devices.iter_mut().find(|d| {
            candidate_id.is_some_and(|hid| d.id.eq_ignore_ascii_case(hid))
                || d.address.eq_ignore_ascii_case(&formatted)
                || (is_invite
                    && d.invite_link
                        .as_deref()
                        .is_some_and(|link| link == formatted))
                || d.routes
                    .iter()
                    .any(|r| r.address.eq_ignore_ascii_case(&formatted))
        }) {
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
        };
        self.state.devices.push(device);
        id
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
    fn selected_device(&self) -> Option<&DeviceEntry> {
        let id = self.state.selected_device_id.as_deref()?;
        self.state.devices.iter().find(|d| d.id == id)
    }

    fn selected_device_mut(&mut self) -> Option<&mut DeviceEntry> {
        let id = self.state.selected_device_id.clone()?;
        self.state.devices.iter_mut().find(|d| d.id == id)
    }

    fn device_by_id_or_selected(&self, payload: &Value) -> Option<&DeviceEntry> {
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

    fn device_by_id_or_selected_mut(&mut self, payload: &Value) -> Option<&mut DeviceEntry> {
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

    fn valid_host_password(pwd: &str) -> bool {
        let count = pwd.chars().count();
        (8..=128).contains(&count)
            && !pwd.chars().all(char::is_whitespace)
            && !pwd.chars().any(char::is_control)
    }

    fn strip_device_prefix(raw: &str) -> &str {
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

    fn parse_live_mode(spec: &str) -> Option<(u32, u32, Option<u32>)> {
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

    fn handle_save_rendezvous_servers(&mut self, action: &str, payload: &Value) -> DispatchResult {
        match Self::extract_rendezvous_servers_payload(payload) {
            Ok(servers) => self.apply_rendezvous_servers_action(action, servers, false),
            Err(err) => {
                self.state.form_error = Some(err.clone());
                self.state.toast = Some(err.clone());
                DispatchResult::err(action, err)
            }
        }
    }

    fn apply_rendezvous_servers_action(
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

    /// Dispatches EVERY macOS MatteWorkspace button/action (`data-action`, `withAction`, `msg`, `data-cmd`, `data-host-toggle`).
    pub fn dispatch_mac_action(&mut self, action: &str, payload: &Value) -> DispatchResult {
        #[cfg(target_os = "macos")]
        if let Some(ref rt) = self.mac_rt {
            rt.sync_from_shared(&mut self.state);
        }
        let res = self.dispatch_mac_action_inner(action, payload);
        self.state.sync_projections();
        #[cfg(target_os = "macos")]
        if self.mac_rt.is_some()
            && res.ok
            && matches!(
                action,
                "save-new"
                    | "delete"
                    | "remove"
                    | "save-remark"
                    | "save-address"
                    | "save-settings"
                    | "favorite"
                    | "toggle-favorite"
                    | "connect"
                    | "open-app"
                    | "select-route"
                    | "route-add"
                    | "route-select"
                    | "route-rename"
                    | "delete-route"
                    | "save-wake-mac"
                    | "select-display"
                    | "add-discovered"
                    | "use-discovered"
            )
        {
            crate::mac_runtime::save_hosts_json(&self.state.devices, &self.state.stream);
        }
        res
    }

    fn dispatch_mac_action_inner(&mut self, action: &str, payload: &Value) -> DispatchResult {
        self.state.form_error = None;
        self.state.toast = None;
        if self.state.app_store
            && (matches!(
                action,
                "updates" | "open-updates" | "choose-update-base" | "open-website" | "host"
            ) || action.starts_with("host-"))
        {
            return DispatchResult::err(action, "App Store 版本不支持该操作。");
        }
        match action {
            // --- Navigation / Modals / Window Chrome ---
            "close" | "home-view" | "answer-cancel" | "cancel-startup" => {
                self.state.modal = None;
                self.state.active_view = "home".into();
                self.state.menu = None;
                self.state.prompt = None;
                self.state.awaiting_access = false;
                self.state.connecting = false;
                DispatchResult::ok(action, if action == "home-view" { "已返回设备主页。" } else { "已关闭弹窗或取消当前操作。" })
            }
            "menu" => {
                let x = payload.get("x").and_then(Value::as_f64).unwrap_or(200.0);
                let y = payload.get("y").and_then(Value::as_f64).unwrap_or(140.0);
                self.state.menu = Some(MenuPosition { x, y });
                DispatchResult::ok(action, "已打开设备菜单。")
            }
            "minimize" | "maximize" | "quit" => {
                DispatchResult::ok(action, format!("已执行窗口动作 {action}。"))
            }
            "about" | "history" | "new" | "apps" | "displays" | "routes" | "edit-address"
            | "remark" => {
                self.state.menu = None;
                self.state.modal = Some(action.to_owned());
                DispatchResult::ok(action, format!("已打开 {action}。"))
            }
            "back-routes" => {
                self.state.modal = Some("routes".into());
                DispatchResult::ok(action, "已返回连接线路。")
            }
            "host-invite-view" => {
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if self.state.host_settings.invite_enabled
                        && self.state.host_settings.invite_link.is_none()
                    {
                        let _ = rt.refresh_invite_state(&mut self.state);
                    }
                }
                self.state.modal = Some("host-invite".into());
                DispatchResult::ok(action, "已打开主机邀请。")
            }
            "live-drawer" => {
                self.state.modal = Some("live-stream".into());
                DispatchResult::ok(action, "已打开串流控制。")
            }
            "host-trusted-devices" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let _ = rt.refresh_device_access(&mut self.state);
                }
                self.state.modal = Some("host-trusted".into());
                DispatchResult::ok(action, "已打开受控端信任设备。")
            }
            "host-access" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let _ = rt.refresh_device_access(&mut self.state);
                }
                self.state.modal = Some("settings".into());
                self.state.settings_scope = "host".into();
                self.state.host_tab = "security".into();
                DispatchResult::ok(action, "已打开安全密码与授权设置。")
            }
            "host-displays" => {
                self.state.modal = Some("settings".into());
                self.state.settings_scope = "host".into();
                self.state.host_tab = "display".into();
                DispatchResult::ok(action, "已打开被控端显示设置。")
            }
            "diagnostics" | "logs" | "updates" | "link" | "qr" | "key-mappings"
            | "native-settings" | "live-stream-mode" => {
                let mut res = DispatchResult::ok(action, format!("已执行 {action}。"));
                if action == "diagnostics" || action == "logs" {
                    let already_diag = self.state.modal.as_deref() == Some("settings")
                        && self.state.settings_scope == "client"
                        && self.state.settings_tab == "diagnostics";
                    self.state.modal = Some("settings".into());
                    self.state.settings_scope = "client".into();
                    self.state.settings_tab = "diagnostics".into();
                    #[cfg(target_os = "macos")]
                    if let Some(rt) = self.mac_rt.as_mut() {
                        rt.refresh_diagnostics_summary(&mut self.state);
                        self.state.logs_text = rt.read_recent_logs();
                        if action == "logs" && already_diag {
                            let log_file = rt.ensure_host_log_file();
                            res.external_url = Some(format!("file://{}", log_file.display()));
                            self.state.toast = Some("已在系统默认应用中打开主机日志文件。".into());
                        } else if action == "diagnostics" && already_diag {
                            let report = rt.export_diagnostics_report(&self.state);
                            if let Ok(path) = report {
                                res.external_url = Some(format!("file://{}", path.display()));
                                self.state.toast = Some(format!("已生成脱敏诊断摘要：{}", path.display()));
                            }
                        }
                    }
                } else if action == "updates" {
                    self.state.modal = Some("settings".into());
                    self.state.settings_scope = "client".into();
                    self.state.settings_tab = "updates".into();
                } else if action == "link" {
                    const COMMUNITY_LINKS: &[&str] = &[
                        "https://github.com/ATIpiu/PiuLink-Community",
                        "https://blog.atipiu.org/community/",
                        "https://github.com/ATIpiu/PiuLink-Community/issues/new/choose",
                        "https://blog.atipiu.org/",
                        "https://space.bilibili.com/113593166",
                        "https://www.xiaohongshu.com/user/profile/63610722000000001f01b8ac",
                        "https://www.douyin.com/user/MS4wLjABAAAAd4xTU3Y2zf-oWyxOcxvolhVusGsPYqmAVfRIlDwt38hJ6WEefz0eEJCE34MAHEtr",
                    ];
                    let idx = payload
                        .get("index")
                        .and_then(|v| {
                            v.as_u64()
                                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                        })
                        .unwrap_or(0) as usize;
                    let url = payload
                        .get("url")
                        .and_then(Value::as_str)
                        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
                        .unwrap_or_else(|| {
                            COMMUNITY_LINKS
                                .get(idx)
                                .copied()
                                .unwrap_or(COMMUNITY_LINKS[0])
                        });
                    self.state.last_external_url = Some(url.to_owned());
                    res.external_url = Some(url.to_owned());
                }
                res
            }
            "settings" | "host-settings" | "host" => {
                self.state.menu = None;
                self.state.modal = Some("settings".into());
                let requested_tab = payload
                    .get("tab")
                    .and_then(Value::as_str)
                    .unwrap_or("stream");
                self.state.settings_tab = if self.state.app_store && requested_tab == "updates" {
                    "stream"
                } else {
                    requested_tab
                }
                .to_owned();
                self.state.host_tab = payload
                    .get("hostTab")
                    .or_else(|| payload.get("tab"))
                    .and_then(Value::as_str)
                    .unwrap_or("security")
                    .to_owned();
                if !self.state.app_store
                    && (action == "host-settings"
                        || action == "host"
                        || payload.get("scope").and_then(Value::as_str) == Some("host"))
                {
                    self.state.settings_scope = "host".into();
                } else {
                    self.state.settings_scope = "client".into();
                }
                DispatchResult::ok(action, "已打开设置。")
            }
            "settings-scope" => {
                let scope = payload
                    .get("scope")
                    .and_then(Value::as_str)
                    .unwrap_or("client");
                self.state.settings_scope = if !self.state.app_store && scope == "host" {
                    "host"
                } else {
                    "client"
                }
                .into();
                DispatchResult::ok(action, format!("设置范围切换为 {}。", self.state.settings_scope))
            }
            "settings-tab" => {
                if let Some(tab) = payload.get("tab").and_then(Value::as_str) {
                    if self.state.app_store && tab == "updates" {
                        return DispatchResult::err(action, "App Store 版本不支持应用内更新。");
                    }
                    self.state.settings_tab = tab.to_owned();
                }
                DispatchResult::ok(action, "已切换设置标签。")
            }
            "host-tab" => {
                if let Some(tab) = payload.get("tab").and_then(Value::as_str) {
                    self.state.host_tab = tab.to_owned();
                }
                DispatchResult::ok(action, "已切换被控端标签。")
            }
            "host-edit-pwd" => DispatchResult::ok(action, "已切换连接密码编辑区。"),
            "new-mode" | "app-filter" => DispatchResult::ok(action, "已更新界面筛选模式。"),

            // --- Theme & Appearance ---
            "set-theme" | "appearance" => {
                if let Some(key) = payload.get("key").and_then(Value::as_str) {
                    match key {
                        "theme" => {
                            if let Some(t) = payload.get("value").and_then(Value::as_str) {
                                if matches!(t, "light" | "dark" | "system") {
                                    self.state.theme = t.to_owned();
                                }
                            }
                        }
                        "transparent" => {
                            if let Some(v) = payload.get("value").and_then(Value::as_bool) {
                                self.state.user_transparent = v;
                            }
                        }
                        "systemReduceTransparency" => {
                            if let Some(v) = payload.get("value").and_then(Value::as_bool) {
                                self.state.system_reduce_transparency = v;
                            }
                        }
                        "reducedMotion" => {
                            if let Some(v) = payload.get("value").and_then(Value::as_bool) {
                                self.state.user_reduced_motion = v;
                            }
                        }
                        "systemReducedMotion" => {
                            if let Some(v) = payload.get("value").and_then(Value::as_bool) {
                                self.state.system_reduced_motion = v;
                            }
                        }
                        "language" => {
                            if let Some(v) = payload.get("value").and_then(Value::as_str) {
                                self.state.prefs.insert("language".into(), Value::String(v.to_owned()));
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(theme) = payload.get("theme").or_else(|| payload.get("tab")).and_then(Value::as_str) {
                    if matches!(theme, "light" | "dark" | "system") {
                        self.state.theme = theme.to_owned();
                    }
                }
                if let Some(v) = payload.get("transparent").and_then(Value::as_bool) {
                    self.state.user_transparent = v;
                }
                if let Some(v) = payload.get("reducedMotion").and_then(Value::as_bool) {
                    self.state.user_reduced_motion = v;
                }
                DispatchResult::ok(action, "已保存外观设置。")
            }

            // --- Device CRUD / Selection / Favorite / Remark / Routes ---
            "select" => {
                let Some(id) = payload
                    .get("id")
                    .or_else(|| payload.get("hostId"))
                    .or_else(|| payload.get("uuid"))
                    .and_then(Value::as_str)
                else {
                    return DispatchResult::err(action, "缺少设备 ID。");
                };
                if self.state.devices.iter().any(|d| d.id == id) {
                    self.state.selected_device_id = Some(id.to_owned());
                    DispatchResult::ok(action, "已选中设备。")
                } else {
                    DispatchResult::err(action, "设备不存在。")
                }
            }
            "paste" => {
                if let Some(text) = payload
                    .get("address")
                    .or_else(|| payload.get("text"))
                    .and_then(Value::as_str)
                {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        self.state.input_address = Some(trimmed.to_owned());
                        self.state.input_revision = self.state.input_revision.wrapping_add(1);
                    }
                }
                DispatchResult::ok(action, "已粘贴地址。")
            }
            "save-found" => {
                let idx_opt = payload.get("index").and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                });
                let (name, raw_addr, found_id) = if let Some(idx) = idx_opt {
                    let Some(found) = self.state.discovered.get(idx as usize).cloned() else {
                        self.state.form_error = Some("未找到所选局域网主机。".into());
                        return DispatchResult::err(action, "未找到所选局域网主机。");
                    };
                    (found.name, found.address, None)
                } else {
                    let n = payload
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_owned();
                    let a = payload
                        .get("address")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_owned();
                    let hid = payload
                        .get("hostId")
                        .or_else(|| payload.get("uuid"))
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    (n, a, hid)
                };
                let port = payload.get("port").and_then(Value::as_str).unwrap_or("");
                let formatted = Self::format_manual_address(&raw_addr, port);
                if formatted.is_empty() {
                    self.state.form_error = Some("请输入主机地址或邀请链接。".into());
                    return DispatchResult::err(action, "请输入主机地址或邀请链接。");
                }
                let is_invite = formatted.contains("://");
                if is_invite {
                    if !Self::valid_invite_url(&formatted) {
                        self.state.form_error = Some("邀请链接格式无效。".into());
                        return DispatchResult::err(action, "邀请链接格式无效。");
                    }
                } else if Endpoint::parse(&formatted).is_err() {
                    self.state.form_error = Some("请输入有效的主机名、IPv4 或 IPv6 地址。".into());
                    return DispatchResult::err(action, "地址格式无效。");
                }
                let display = if name.is_empty() {
                    if is_invite {
                        "新主机".into()
                    } else {
                        Endpoint::parse(&formatted)
                            .map(|ep| ep.host)
                            .unwrap_or_else(|_| formatted.clone())
                    }
                } else {
                    name
                };
                let id = self.upsert_saved_device(found_id.as_deref(), display, formatted, is_invite);
                self.state.selected_device_id = Some(id);
                self.state.modal = None;
                self.state.menu = None;
                self.state.status = "已添加设备。".into();
                DispatchResult::ok(action, "已添加设备。")
            }
            "save-new" => {
                let name = payload
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let raw_addr = payload
                    .get("address")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let port = payload.get("port").and_then(Value::as_str).unwrap_or("");
                let incoming_id = payload
                    .get("hostId")
                    .or_else(|| payload.get("uuid"))
                    .and_then(Value::as_str);
                let formatted = Self::format_manual_address(raw_addr, port);
                if formatted.is_empty() {
                    self.state.form_error = Some("请输入主机地址或邀请链接。".into());
                    return DispatchResult::err(action, "请输入主机地址或邀请链接。");
                }
                let is_invite = formatted.contains("://");
                if is_invite {
                    if !Self::valid_invite_url(&formatted) {
                        self.state.form_error = Some("邀请链接格式无效。".into());
                        return DispatchResult::err(action, "邀请链接格式无效。");
                    }
                } else if Endpoint::parse(&formatted).is_err() {
                    self.state.form_error = Some("请输入有效的主机名、IPv4 或 IPv6 地址。".into());
                    return DispatchResult::err(action, "地址格式无效。");
                }
                let host_name = if name.is_empty() {
                    if is_invite {
                        "新主机".into()
                    } else {
                        Endpoint::parse(&formatted)
                            .map(|ep| ep.host)
                            .unwrap_or_else(|_| formatted.clone())
                    }
                } else {
                    name.to_owned()
                };
                let id = self.upsert_saved_device(incoming_id, host_name, formatted, is_invite);
                self.state.selected_device_id = Some(id);
                self.state.modal = None;
                self.state.menu = None;
                self.state.status = "已添加设备。".into();
                DispatchResult::ok(action, "已添加设备。")
            }
            "remove" => {
                let Some(id) = payload
                    .get("id")
                    .or_else(|| payload.get("uuid"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .or_else(|| self.state.selected_device_id.clone())
                else {
                    return DispatchResult::err(action, "未选中设备。");
                };
                let removing_selected = self
                    .state
                    .selected_device_id
                    .as_deref()
                    .is_some_and(|sel| sel.eq_ignore_ascii_case(&id));
                self.state.devices.retain(|d| !d.id.eq_ignore_ascii_case(&id));
                if removing_selected {
                    self.state.selected_device_id = self.state.devices.first().map(|d| d.id.clone());
                    self.state.connecting = false;
                    self.state.awaiting_access = false;
                    self.state.pairing_in_progress = false;
                    self.state.prompt = None;
                    self.state.live_stream.active = false;
                    self.state.live_stream.available = false;
                    if self.state.modal.as_deref() == Some("live-stream") {
                        self.state.modal = None;
                    }
                }
                self.state.menu = None;
                self.state.status = "已移除设备。".into();
                DispatchResult::ok(action, "已移除设备。")
            }
            "toggle-favorite" => {
                if let Some(app_name) = payload.get("app").and_then(Value::as_str) {
                    if let Some(app) = self
                        .state
                        .apps
                        .iter_mut()
                        .find(|a| a.name.eq_ignore_ascii_case(app_name))
                    {
                        app.favorite = !app.favorite;
                        return DispatchResult::ok(
                            action,
                            if app.favorite { "已收藏应用。" } else { "已取消收藏应用。" },
                        );
                    }
                    return DispatchResult::err(action, "未找到应用。");
                }
                let Some(dev) = self.device_by_id_or_selected_mut(payload) else {
                    return DispatchResult::err(action, "未选中设备。");
                };
                dev.favorite = !dev.favorite;
                DispatchResult::ok(action, if dev.favorite { "已收藏。" } else { "已取消收藏。" })
            }
            "save-remark" => {
                let remark = payload
                    .get("remark")
                    .or_else(|| payload.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                let Some(dev) = self.device_by_id_or_selected_mut(payload) else {
                    return DispatchResult::err(action, "未选中设备。");
                };
                if dev.host_name.is_empty() {
                    dev.host_name = dev.name.clone();
                }
                dev.remark = remark;
                dev.name = if dev.remark.is_empty() {
                    dev.host_name.clone()
                } else {
                    dev.remark.clone()
                };
                self.state.modal = None;
                DispatchResult::ok(action, "已保存备注。")
            }
            "save-address" => {
                let addr = payload.get("address").and_then(Value::as_str).unwrap_or("").trim();
                let Ok(ep) = Endpoint::parse(addr) else {
                    self.state.form_error = Some("地址无效。".into());
                    return DispatchResult::err(action, "地址无效。");
                };
                let normalized = ep.authority(ep.port);
                let Some(dev) = self.device_by_id_or_selected_mut(payload) else {
                    return DispatchResult::err(action, "未选中设备。");
                };
                dev.address = normalized;
                self.state.modal = None;
                DispatchResult::ok(action, "已更新主机地址。")
            }
            "route-add" => {
                let raw = payload.get("address").and_then(Value::as_str).unwrap_or("").trim();
                let raw_label = payload
                    .get("label")
                    .or_else(|| payload.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let use_p2p = payload
                    .get("useP2p")
                    .or_else(|| payload.get("tunnel"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let is_invite = raw.contains("://");
                if use_p2p && !is_invite {
                    self.state.form_error = Some("仅邀请链接线路支持跨网 P2P。".into());
                    return DispatchResult::err(action, "仅邀请链接线路支持跨网 P2P。");
                }
                let normalized = if is_invite {
                    if !Self::valid_invite_url(raw) {
                        self.state.form_error = Some("邀请链接格式无效。".into());
                        return DispatchResult::err(action, "邀请链接格式无效。");
                    }
                    raw.to_owned()
                } else {
                    let Ok(ep) = Endpoint::parse(raw) else {
                        self.state.form_error = Some("线路地址无效。".into());
                        return DispatchResult::err(action, "线路地址无效。");
                    };
                    ep.authority(ep.port)
                };
                let label = if raw_label.is_empty() {
                    "备用线路".to_owned()
                } else {
                    raw_label.to_owned()
                };
                let Some(dev) = self.selected_device_mut() else {
                    return DispatchResult::err(action, "未选中设备。");
                };
                if dev.routes.iter().any(|r| r.address.eq_ignore_ascii_case(&normalized) && r.use_p2p == use_p2p) {
                    self.state.form_error = Some("已存在这条线路。".into());
                    return DispatchResult::err(action, "已存在这条线路。");
                }
                dev.routes.push(RouteEntry {
                    id: Uuid::new_v4().to_string(),
                    label,
                    detail: normalized.clone(),
                    address: normalized,
                    active: false,
                    invite: is_invite,
                    use_p2p,
                });
                DispatchResult::ok(action, "已添加线路。")
            }
            "route-select" => {
                let route_id = payload
                    .get("routeId")
                    .or_else(|| payload.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let Some(dev) = self.selected_device_mut() else {
                    return DispatchResult::err(action, "未选中设备。");
                };
                if route_id.is_empty() {
                    dev.preferred_route_id = None;
                    for r in &mut dev.routes {
                        r.active = false;
                    }
                    return DispatchResult::ok(action, "已切换为默认线路。");
                }
                if dev.routes.iter().any(|r| r.id == route_id) {
                    dev.preferred_route_id = Some(route_id.clone());
                    for r in &mut dev.routes {
                        r.active = r.id == route_id;
                    }
                    DispatchResult::ok(action, "已切换首选线路。")
                } else {
                    DispatchResult::err(action, "线路不存在。")
                }
            }
            "rename-route" | "route-rename" => {
                let route_id = payload
                    .get("routeId")
                    .or_else(|| payload.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let label = payload
                    .get("label")
                    .or_else(|| payload.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if action == "rename-route" && label.is_empty() {
                    self.state.modal = Some("renaming".into());
                    return DispatchResult::ok(action, "已打开重命名线路。");
                }
                let Some(dev) = self.selected_device_mut() else {
                    return DispatchResult::err(action, "未选中设备。");
                };
                if let Some(r) = dev.routes.iter_mut().find(|r| r.id == route_id) {
                    if !label.is_empty() {
                        r.label = label.to_owned();
                    }
                    self.state.modal = Some("routes".into());
                    DispatchResult::ok(action, "已重命名线路。")
                } else {
                    DispatchResult::err(action, "线路不存在。")
                }
            }
            "delete-route" => {
                let route_id = payload
                    .get("routeId")
                    .or_else(|| payload.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let Some(dev) = self.selected_device_mut() else {
                    return DispatchResult::err(action, "未选中设备。");
                };
                dev.routes.retain(|r| r.id != route_id);
                if dev.preferred_route_id.as_deref() == Some(route_id) {
                    dev.preferred_route_id = None;
                }
                DispatchResult::ok(action, "已删除线路。")
            }
            "use-history" => {
                let addr_from_index = payload
                    .get("index")
                    .and_then(|v| {
                        v.as_u64()
                            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                    })
                    .and_then(|idx| self.state.history.get(idx as usize).cloned());
                if let Some(item) = addr_from_index {
                    if let Some(matching) = self
                        .state
                        .devices
                        .iter()
                        .find(|d| d.address == item.detail || d.name == item.name)
                        .map(|d| d.id.clone())
                    {
                        self.state.selected_device_id = Some(matching);
                    } else if let Some(dev) = self.selected_device_mut() {
                        dev.address = item.detail;
                    }
                } else if let Some(addr) = payload.get("address").and_then(Value::as_str) {
                    if let Some(dev) = self.selected_device_mut() {
                        dev.address = addr.to_owned();
                    }
                }
                self.state.modal = None;
                self.state.menu = None;
                DispatchResult::ok(action, "已应用历史连接线路。")
            }

            // --- Streaming / Connection / Auth / Wake / SSH / Files ---
            "connect" | "open-app" => {
                #[allow(unused_variables)]
                let app_name = payload
                    .get("app")
                    .and_then(Value::as_str)
                    .unwrap_or("Desktop")
                    .to_owned();
                let Some(dev_clone) = self.selected_device_mut().cloned() else {
                    return DispatchResult::err(action, "请先选择要连接的设备。");
                };
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if let Err(err) = rt.launch_stream(
                        &dev_clone,
                        &app_name,
                        &self.state.stream,
                        &self.state.rendezvous_servers,
                    ) {
                        self.state.form_error = Some(err.clone());
                        self.state.status = err.clone();
                        return DispatchResult::err(action, err);
                    }
                }
                let dev_name = dev_clone.name.clone();
                let addr = dev_clone.address.clone();
                if let Some(dev) = self.selected_device_mut() {
                    if !dev.history.contains(&addr) {
                        dev.history.push(addr.clone());
                    }
                }
                self.state.history.retain(|h| h.detail != addr);
                self.state.history.insert(
                    0,
                    HistoryItem {
                        name: dev_name,
                        detail: addr,
                        available: true,
                    },
                );
                if self.state.history.len() > 20 {
                    self.state.history.truncate(20);
                }
                self.state.live_stream.active = true;
                self.state.live_stream.available = true;
                self.state.connecting = false;
                self.state.modal = None;
                self.state.menu = None;
                self.state.status = "串流已连接。".into();
                DispatchResult::ok(action, "串流已连接。")
            }
            "disconnect-stream" => {
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    rt.stop_stream();
                }
                self.state.live_stream.active = false;
                self.state.live_stream.available = false;
                if self.state.modal.as_deref() == Some("live-stream") {
                    self.state.modal = None;
                }
                self.state.menu = None;
                self.state.status = "已断开串流。".into();
                DispatchResult::ok(action, "已断开串流。")
            }
            "disconnect-p2p" => {
                self.state.p2p_connected = false;
                self.state.menu = None;
                self.state.status = "已断开 P2P 隧道。".into();
                DispatchResult::ok(action, "已断开 P2P 隧道。")
            }
            "answer-confirm" | "answer-once" | "answer-password" => {
                self.state.awaiting_access = false;
                self.state.modal = None;
                self.state.prompt = None;
                self.state.status = "已提交访问验证。".into();
                DispatchResult::ok(action, "已提交访问验证。")
            }
            "discover" => {
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    self.state.discovered = crate::mac_runtime::discover_lan_hosts();
                }
                self.state.modal = Some("discovered".into());
                self.state.status = "已完成局域网扫描。".into();
                DispatchResult::ok(action, "已完成局域网扫描。")
            }
            "refresh-apps" | "refresh-displays" => {
                #[cfg(target_os = "macos")]
                if action == "refresh-apps" {
                    let selected = self.selected_device_mut().cloned();
                    if let (Some(ref rt), Some(dev)) = (self.mac_rt.as_ref(), selected) {
                        if let Ok(apps) = rt.refresh_apps(&dev) {
                            if let Some(d) = self.selected_device_mut() {
                                d.apps = apps;
                            }
                        }
                    }
                }
                self.state.status = format!("已完成 {action}。");
                DispatchResult::ok(action, format!("已完成 {action}。"))
            }
            "select-display" => {
                let selected_id = payload
                    .get("displayId")
                    .or_else(|| payload.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.state.selected_display_id = selected_id.clone();
                self.state.stream.display_id = selected_id.unwrap_or_default();
                for disp in &mut self.state.displays {
                    disp.selected =
                        Some(disp.id.as_str()) == self.state.selected_display_id.as_deref();
                }
                DispatchResult::ok(action, "已选择目标显示器。")
            }
            "save-settings" | "pick-engine" | "reset-engine" => {
                if action == "reset-engine" {
                    self.state.engine_path.clear();
                    self.state.stream.engine_path.clear();
                } else if let Some(path) = payload.get("enginePath").and_then(Value::as_str) {
                    self.state.engine_path = path.to_owned();
                    self.state.stream.engine_path = path.to_owned();
                } else if let Some(draft) = payload.get("draft") {
                    let read_str = |k: &str| -> Option<String> {
                        draft.get(k).and_then(|v| {
                            v.as_str()
                                .map(str::to_owned)
                                .or_else(|| v.as_u64().map(|n| n.to_string()))
                                .or_else(|| v.as_i64().map(|n| n.to_string()))
                        })
                    };
                    let read_u32 = |k: &str| -> Option<u32> {
                        draft.get(k).and_then(|v| {
                            v.as_u64()
                                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                        }).and_then(|n| u32::try_from(n).ok())
                    };
                    let read_bool = |k: &str| -> Option<bool> {
                        draft.get(k).and_then(|v| {
                            v.as_bool().or_else(|| match v.as_str() {
                                Some("true") | Some("1") => Some(true),
                                Some("false") | Some("0") => Some(false),
                                _ => None,
                            })
                        })
                    };
                    if let Some(p) = read_str("enginePath") {
                        self.state.engine_path = p.clone();
                        self.state.stream.engine_path = p;
                    }
                    if let Some(v) = read_str("resolution") {
                        self.state.stream.resolution = v;
                    }
                    if let Some(v) = read_str("fps") {
                        self.state.stream.fps = v;
                    }
                    if let Some(v) = read_u32("bitrate") {
                        self.state.stream.bitrate = v.clamp(500, 150_000);
                    }
                    if let Some(v) = read_str("bitrateMode") {
                        self.state.stream.bitrate_mode = v;
                    }
                    if let Some(v) = read_str("hostGamepad") {
                        self.state.stream.host_gamepad = v;
                    }
                    if let Some(v) = read_str("hostMicrophone") {
                        self.state.stream.host_microphone = v;
                    }
                    if let Some(v) = read_str("codec") {
                        self.state.stream.codec = v;
                    }
                    if let Some(v) = read_str("displayMode") {
                        self.state.stream.display_mode = v;
                    }
                    if let Some(v) = read_str("audioMode") {
                        self.state.stream.audio_mode = v;
                    }
                    if let Some(v) = read_bool("hdr") {
                        self.state.stream.hdr = v;
                    }
                    if let Some(v) = read_bool("yuv444") {
                        self.state.stream.yuv444 = v;
                    }
                    if let Some(v) = read_str("colorRange") {
                        self.state.stream.color_range = v;
                    }
                    if let Some(v) = read_u32("displayScalePercent") {
                        if matches!(
                            v,
                            0 | 100 | 125 | 150 | 175 | 200 | 225 | 250 | 300 | 350 | 400 | 450 | 500
                        ) {
                            self.state.stream.display_scale_percent = v;
                        }
                    }
                    if let Some(v) = read_bool("contentAdaptive") {
                        self.state.stream.content_adaptive = v;
                    }
                    if let Some(v) = read_bool("holdQualityOnLoss") {
                        self.state.stream.hold_quality_on_loss = v;
                    }
                    if let Some(v) = read_bool("gatherWindows") {
                        self.state.stream.gather_windows = v;
                    }
                    if let Some(v) = read_bool("desktopMouse") {
                        self.state.stream.desktop_mouse = v;
                    }
                    if let Some(v) = read_bool("vsync") {
                        self.state.stream.vsync = v;
                    }
                    if let Some(v) = read_bool("framePacing") {
                        self.state.stream.frame_pacing = v;
                    }
                    if let Some(v) = read_bool("audioOnHost") {
                        self.state.stream.audio_on_host = v;
                    }
                    if let Some(v) = read_bool("muteOnBlur") {
                        self.state.stream.mute_on_blur = v;
                    }
                    if let Some(v) = read_bool("multipleGamepads") {
                        self.state.stream.multiple_gamepads = v;
                    }
                    if let Some(v) = read_str("captureSystemKeys") {
                        self.state.stream.capture_system_keys = v;
                    }
                    if let Some(v) = read_bool("autoMicrophoneOnDemand") {
                        self.state.stream.auto_microphone_on_demand = v;
                    }
                    if let Some(v) = read_bool("backgroundGamepad") {
                        self.state.stream.background_gamepad = v;
                    }
                    if let Some(v) = read_bool("swapGamepadFaceButtons") {
                        self.state.stream.swap_gamepad_face_buttons = v;
                    }
                    if let Some(v) = read_u32("gamepadDeadzonePercent") {
                        self.state.stream.gamepad_deadzone_percent = v.min(50);
                    }
                    if let Some(v) = read_bool("macClipboard") {
                        self.state.stream.mac_clipboard = v;
                    }
                    if let Some(v) = read_bool("shareClipboard") {
                        self.state.stream.share_clipboard = v;
                    }
                    if let Some(v) = read_bool("clipboardPrivacyFilter") {
                        self.state.stream.clipboard_privacy_filter = v;
                    }
                    if let Some(v) = read_bool("virtualFileDrag") {
                        self.state.stream.virtual_file_drag = v;
                    }
                    if let Some(v) = read_bool("sharedRust") {
                        self.state.stream.shared_rust = v;
                    }
                    if let Some(v) = read_str("displayId") {
                        self.state.stream.display_id = v.clone();
                        self.state.selected_display_id = (!v.is_empty()).then_some(v);
                    }
                }
                self.state.status = "设置已保存。".into();
                DispatchResult::ok(action, "设置已保存。")
            }
            "saveRendezvousServers" | "save-rendezvous-servers" => {
                self.handle_save_rendezvous_servers(action, payload)
            }
            "resetRendezvousServers" | "reset-rendezvous-servers" => {
                self.apply_rendezvous_servers_action(action, default_rendezvous_servers(), true)
            }
            "save-custom-port" => {
                let enabled = payload.get("enabled").and_then(Value::as_bool);
                if enabled == Some(false) {
                    self.state.custom_port = None;
                    return DispatchResult::ok(action, "已恢复默认发现端口 48989。");
                }
                let port_val = payload.get("port");
                if enabled.is_none() && (port_val.is_none() || matches!(port_val, Some(Value::Null))) {
                    self.state.custom_port = None;
                    return DispatchResult::ok(action, "已恢复默认发现端口 48989。");
                }
                let port_opt = port_val.and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                });
                match port_opt {
                    Some(p) if p <= u16::MAX as u64 && Self::host_port_valid(p as u16) => {
                        self.state.custom_port = Some(p as u16);
                        DispatchResult::ok(action, format!("已保存自定义发现端口 {p}。"))
                    }
                    _ => {
                        self.state.form_error = Some("请输入 1029–65514 之间且不与服务冲突的端口。".into());
                        DispatchResult::err(action, "端口无效。")
                    }
                }
            }
            "save-wake-mac" => {
                let mac = payload.get("mac").and_then(Value::as_str).unwrap_or("").trim();
                let Some(dev) = self.selected_device_mut() else {
                    return DispatchResult::err(action, "未选中设备。");
                };
                dev.mac_address = (!mac.is_empty()).then_some(mac.to_owned());
                self.state.status = "已保存唤醒 MAC 地址。".into();
                DispatchResult::ok(action, "已保存唤醒 MAC 地址。")
            }
            "read-wake-mac" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let Some(dev) = self.selected_device().cloned() else {
                        return DispatchResult::err(action, "未选中设备。");
                    };
                    match rt.read_device_mac(&dev) {
                        Ok(mac) => {
                            if let Some(d) = self.selected_device_mut() {
                                d.mac_address = Some(mac.clone());
                            }
                            let msg = format!("已读取主机 MAC 地址：{mac}");
                            self.state.status = msg.clone();
                            return DispatchResult::ok(action, msg);
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(action, err);
                        }
                    }
                }
                if let Some(dev) = self.selected_device_mut() {
                    if dev.mac_address.is_none() {
                        dev.mac_address = Some("AA:BB:CC:DD:EE:FF".into());
                    }
                }
                self.state.status = "已读取主机 MAC 地址。".into();
                DispatchResult::ok(action, "已读取主机 MAC 地址。")
            }
            "wake" => {
                self.state.menu = None;
                let Some(dev) = self.device_by_id_or_selected(payload).cloned() else {
                    return DispatchResult::err(action, "未选中设备。");
                };
                let mac = dev.mac_address.as_deref().unwrap_or("").trim();
                if mac.is_empty() {
                    let msg = "请先保存主机网卡的 MAC 地址。";
                    self.state.status = msg.into();
                    self.state.toast = Some(msg.into());
                    return DispatchResult::err(action, msg);
                }
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    if let Err(err) = Self::send_wol_magic_packet(mac) {
                        self.state.status = err.clone();
                        self.state.toast = Some(err.clone());
                        return DispatchResult::err(action, err);
                    }
                }
                let msg = format!("已向「{}」发送唤醒包。", dev.name);
                self.state.status = msg.clone();
                self.state.toast = Some(msg.clone());
                DispatchResult::ok(action, msg)
            }
            "ssh" => {
                self.state.menu = None;
                let Some(dev) = self.device_by_id_or_selected(payload) else {
                    return DispatchResult::err(action, "未选中设备。");
                };
                let preferred_addr = dev
                    .preferred_route_id
                    .as_deref()
                    .and_then(|rid| dev.routes.iter().find(|r| r.id == rid))
                    .map(|r| r.address.as_str());
                let Some(url) = preferred_addr
                    .and_then(Self::format_ssh_url)
                    .or_else(|| Self::format_ssh_url(&dev.address))
                else {
                    return DispatchResult::err(action, "当前线路不支持 SSH。");
                };
                self.state.last_ssh_url = Some(url.clone());
                let mut res = DispatchResult::ok(action, "已生成 SSH 连接地址。");
                res.ssh_url = Some(url);
                res
            }
            "transfer" | "transfer-folder" | "host-send-files" => {
                self.state.menu = None;
                let _path = payload.get("path").and_then(Value::as_str).unwrap_or("");
                let _is_dir = action == "transfer-folder"
                    || payload.get("directory").and_then(Value::as_bool) == Some(true);
                #[cfg(target_os = "macos")]
                if let Some(rt) = self.mac_rt.as_mut() {
                    if !_path.is_empty() {
                        match rt.send_host_files(_path, _is_dir) {
                            Ok(msg) => {
                                self.state.status = msg.clone();
                                return DispatchResult::ok(action, msg);
                            }
                            Err(err) => {
                                self.state.form_error = Some(err.clone());
                                return DispatchResult::err(action, err);
                            }
                        }
                    }
                }
                self.state.status = "已发起文件传输。".into();
                DispatchResult::ok(action, "已发起文件传输。")
            }
            "host-refresh" => {
                #[cfg(target_os = "macos")]
                if let Some(rt) = self.mac_rt.as_mut() {
                    rt.refresh_on_wake(&mut self.state);
                }
                DispatchResult::ok(action, "已刷新主机与显示状态。")
            }

            // --- Logs / Updates / Community ---
            "refresh-logs" | "copy-logs" | "open-log-dir" | "export-skill" | "open-updates"
            | "check-updates" | "choose-update-base" | "open-website" => {
                let mut res = DispatchResult::ok(action, format!("已执行 {action}。"));
                if (action == "open-updates" || action == "check-updates") && !self.state.app_store {
                    self.state.modal = Some("settings".into());
                    self.state.settings_scope = "client".into();
                    self.state.settings_tab = "updates".into();
                    #[cfg(target_os = "macos")]
                    if let Some(rt) = self.mac_rt.as_ref() {
                        match rt.check_updates("0.1.33") {
                            Ok(msg) => {
                                self.state.status = msg.clone();
                                res.message = msg;
                            }
                            Err(err) => {
                                self.state.status = err.clone();
                                res.message = err;
                            }
                        }
                    }
                } else if action == "refresh-logs" {
                    #[cfg(target_os = "macos")]
                    if let Some(rt) = self.mac_rt.as_ref() {
                        self.state.logs_text = rt.read_recent_logs();
                    }
                } else if action == "open-log-dir" {
                    #[cfg(target_os = "macos")]
                    if let Some(rt) = self.mac_rt.as_ref() {
                        let _ = rt.ensure_host_log_file();
                        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
                        res.external_url = Some(format!("file://{home}/Library/Logs/PiuLink"));
                    }
                } else if action == "export-skill" {
                    #[cfg(target_os = "macos")]
                    if let Some(rt) = self.mac_rt.as_ref() {
                        match rt.export_diagnostics_report(&self.state) {
                            Ok(path) => {
                                let msg = format!("已导出 AI 诊断报告：{}", path.display());
                                self.state.toast = Some(msg.clone());
                                res.message = msg;
                                if let Some(parent) = path.parent() {
                                    res.external_url = Some(format!("file://{}", parent.display()));
                                }
                            }
                            Err(err) => {
                                self.state.toast = Some(err.clone());
                                return DispatchResult::err(action, err);
                            }
                        }
                    }
                } else if action == "open-website" {
                    let url = "https://blog.atipiu.org/piulink/";
                    self.state.last_external_url = Some(url.into());
                    res.external_url = Some(url.into());
                }
                res
            }
            "clear-logs" => {
                self.state.logs_text.clear();
                DispatchResult::ok(action, "已清空日志。")
            }

            // --- Live Stream Commands (`live-cmd` / `live-command` / `live-apply-mode`) ---
            "live-apply-mode" => {
                let spec = payload.get("mode").and_then(Value::as_str).unwrap_or("");
                let Some((w, h, fps)) = Self::parse_live_mode(spec) else {
                    self.state.form_error = Some("画面分辨率或帧率格式无效。".into());
                    return DispatchResult::err(action, "画面分辨率或帧率格式无效。");
                };
                self.state.live_stream.current_width = w;
                self.state.live_stream.current_height = h;
                if let Some(f) = fps {
                    self.state.live_stream.current_fps = f;
                }
                let msg = format!("已热切换画面 {w}x{h}@{} FPS", self.state.live_stream.current_fps);
                self.state.toast = Some(msg.clone());
                DispatchResult::ok(action, msg)
            }
            "live-cmd" | "live-command" => {
                let cmd = payload.get("cmd").and_then(Value::as_str).unwrap_or("");
                let res = self.dispatch_live_or_host_cmd(cmd, payload);
                if res.ok && !res.message.is_empty() {
                    self.state.toast = Some(res.message.clone());
                }
                res
            }

            // --- Host Service / Approval / Security / Port / Devices ---
            "host-toggle-service" | "host-toggle" => {
                let target_enabled = payload
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.state.host_settings.running);
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if target_enabled {
                        let port = self.state.host_settings.port;
                        let name = self.state.machine_name.clone();
                        if let Err(err) = rt.start_host(port, &name) {
                            self.state.host_summary.error = Some(err.clone());
                            self.state.host_settings.running = false;
                            return DispatchResult::err(action, err);
                        }
                        self.state.host_summary.error = None;
                        self.state.host_settings.running = true;
                        let _ = rt.refresh_device_access(&mut self.state);
                        let _ = rt.refresh_invite_state(&mut self.state);
                    } else {
                        rt.stop_host();
                        self.state.host_settings.running = false;
                        self.state.host_settings.invite_enabled = false;
                        self.state.host_settings.invite_link = None;
                        self.state.host_summary.invite_qr_size = 0;
                        self.state.host_summary.invite_qr_path = None;
                    }
                    return DispatchResult::ok(
                        action,
                        if self.state.host_settings.running { "已启动本机被控服务。" } else { "已停止本机被控服务。" },
                    );
                }
                self.state.host_settings.running = target_enabled;
                DispatchResult::ok(
                    action,
                    if self.state.host_settings.running { "已启动本机被控服务。" } else { "已停止本机被控服务。" },
                )
            }
            "host-save-port" => {
                let port = payload
                    .get("port")
                    .or_else(|| payload.get("value"))
                    .and_then(|v| {
                        v.as_u64()
                            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                    })
                    .unwrap_or(0);
                if port > u16::MAX as u64 || !Self::host_port_valid(port as u16) {
                    let msg = "请输入 1029–65514 之间且与 PiuLink 服务无冲突的端口。";
                    self.state.form_error = Some(msg.into());
                    return DispatchResult::err(action, msg);
                }
                let p = port as u16;
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    if self.state.host_settings.running {
                        let msg = "停止主机后才能更改串流端口。";
                        self.state.form_error = Some(msg.into());
                        return DispatchResult::err(action, msg);
                    }
                    if let Err(err) = crate::mac_runtime::write_host_port(
                        &crate::mac_runtime::host_profile_dir(),
                        (p != 48989).then_some(p),
                    ) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(action, err);
                    }
                }
                self.state.host_settings.port = p;
                self.state.host_settings.custom_port_enabled = p != 48989;
                self.state.host_settings.custom_port = (p != 48989).then_some(p);
                DispatchResult::ok(action, format!("已应用主机端口 {p}。"))
            }
            "host-toggle-pwd" => {
                let next_enabled = !self.state.host_settings.password_enabled;
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.save_device_access(next_enabled, None, &mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(action, err);
                    }
                    return DispatchResult::ok(action, "已更新主机密码开关。");
                }
                self.state.host_settings.password_enabled = next_enabled;
                self.state.host_settings.has_password =
                    self.state.host_settings.password_enabled && self.state.host_settings.password_hash_set;
                if !self.state.host_settings.has_password {
                    self.state.host_settings.allow_public_direct = false;
                    self.state.host_settings.public_direct = false;
                    #[cfg(target_os = "macos")]
                    if let Some(ref mut rt) = self.mac_rt {
                        let _ = rt.revoke_invite(&mut self.state);
                    }
                    self.state.host_settings.invite_enabled = false;
                    self.state.host_settings.invite_link = None;
                }
                DispatchResult::ok(action, "已更新主机密码开关。")
            }
            "host-save-pwd" => {
                let pwd = payload.get("password").and_then(Value::as_str).unwrap_or("");
                if !Self::valid_host_password(pwd) {
                    let msg = "连接密码需为 8–128 位有效字符，且不能全为空白或包含控制字符。";
                    self.state.form_error = Some(msg.into());
                    return DispatchResult::err(action, msg);
                }
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.save_device_access(true, Some(pwd), &mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(action, err);
                    }
                    return DispatchResult::ok(action, "已保存主机连接密码。");
                }
                self.state.host_settings.password_hash_set = true;
                self.state.host_settings.password_enabled = true;
                self.state.host_settings.has_password = true;
                DispatchResult::ok(action, "已保存主机连接密码。")
            }
            "host-approval-allow" | "host-approval-ignore" | "host-approval-trust" => {
                let Some(pending) = self.state.host_settings.pending_approval.clone() else {
                    return DispatchResult::ok(action, "当前无待审批请求。");
                };
                if action == "host-approval-trust" && !self.state.host_settings.has_password {
                    let msg = "未设置连接密码时无法永久信任设备，请先在「安全」页设置连接密码，或选择「仅本次允许」。";
                    self.state.form_error = Some(msg.into());
                    self.state.toast = Some(msg.into());
                    return DispatchResult::err(action, msg);
                }
                if action == "host-approval-trust" && self.state.host_settings.has_password {
                    let verified = payload.get("passwordVerified").and_then(Value::as_bool).unwrap_or(false);
                    let supplied_pwd = payload.get("password").and_then(Value::as_str);
                    #[cfg(target_os = "macos")]
                    if let (Some(ref rt), Some(pwd)) = (&self.mac_rt, supplied_pwd) {
                        if let Err(err) = rt.verify_password(pwd) {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(action, err);
                        }
                    } else if !verified {
                        let mut res = DispatchResult::err(action, "授予永久信任前必须先验证主机连接密码。");
                        res.requires_password_verification = true;
                        self.state.form_error = Some(res.message.clone());
                        return res;
                    }
                    #[cfg(not(target_os = "macos"))]
                    if !verified {
                        let _ = supplied_pwd;
                        let mut res = DispatchResult::err(action, "授予永久信任前必须先验证主机连接密码。");
                        res.requires_password_verification = true;
                        self.state.form_error = Some(res.message.clone());
                        return res;
                    }
                }
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let decision = match action {
                        "host-approval-allow" => "once",
                        "host-approval-trust" => "trust",
                        _ => "deny",
                    };
                    if let Err(err) = rt.decide_approval(&pending.id, decision, &mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(action, err);
                    }
                    return DispatchResult::ok(action, format!("已处理「{}」的访问请求。", pending.device_name));
                }
                self.state.host_settings.pending_approval = None;
                DispatchResult::ok(action, format!("已处理「{}」的访问请求。", pending.device_name))
            }
            "host-invite-enable" => {
                if !self.state.host_settings.has_password {
                    let msg = "未设置主机连接密码，无法开启公网 P2P 直连，请先在「安全」页设置连接密码。";
                    self.state.host_settings.allow_public_direct = false;
                    self.state.host_settings.public_direct = false;
                    self.state.host_settings.invite_enabled = false;
                    self.state.form_error = Some(msg.into());
                    self.state.toast = Some(msg.into());
                    return DispatchResult::err(action, msg);
                }
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if let Err(err) = rt.create_invite(&mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(action, err);
                    }
                    self.state.host_settings.allow_public_direct = true;
                    self.state.host_settings.public_direct = true;
                    return DispatchResult::ok(action, "已开启主机邀请。");
                }
                self.state.host_settings.invite_enabled = true;
                self.state.host_settings.allow_public_direct = true;
                self.state.host_settings.public_direct = true;
                if self.state.host_settings.invite_link.is_none() {
                    let primary = self.state.primary_rendezvous_server();
                    self.state.host_settings.invite_link =
                        Some(invite_join_url(&primary, &Uuid::new_v4().to_string()));
                }
                DispatchResult::ok(action, "已开启主机邀请。")
            }
            "host-invite-disable" => {
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if let Err(err) = rt.revoke_invite(&mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(action, err);
                    }
                    self.state.host_settings.allow_public_direct = false;
                    self.state.host_settings.public_direct = false;
                    if self.state.modal.as_deref() == Some("host-invite") {
                        self.state.modal = None;
                    }
                    return DispatchResult::ok(action, "已关闭主机邀请。");
                }
                self.state.host_settings.invite_enabled = false;
                self.state.host_settings.allow_public_direct = false;
                self.state.host_settings.public_direct = false;
                self.state.host_settings.invite_link = None;
                if self.state.modal.as_deref() == Some("host-invite") {
                    self.state.modal = None;
                }
                DispatchResult::ok(action, "已关闭主机邀请。")
            }
            "host-invite-rotate" => {
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if let Err(err) = rt.renew_or_rotate_invite(&mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(action, err);
                    }
                    return DispatchResult::ok(action, "已刷新主机邀请链接。");
                }
                let primary = self.state.primary_rendezvous_server();
                self.state.host_settings.invite_link =
                    Some(invite_join_url(&primary, &Uuid::new_v4().to_string()));
                DispatchResult::ok(action, "已刷新主机邀请链接。")
            }
            "host-disconnect-session" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.disconnect_session() {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(action, err);
                    }
                }
                self.state.host_settings.active_session_peer = None;
                self.state.host_settings.active_stream_count = 0;
                DispatchResult::ok(action, "已断开当前串流会话。")
            }
            "host-invite-copy" | "host-console" | "host-trusted-refresh" => {
                let mut res = DispatchResult::ok(action, format!("已执行 {action}。"));
                if action == "host-invite-copy" {
                    self.state.toast = Some("已复制邀请链接".into());
                } else if action == "host-console" {
                    let https_port = self.state.host_settings.port.saturating_add(1);
                    let url = format!("https://127.0.0.1:{https_port}/");
                    self.state.last_external_url = Some(url.clone());
                    res.external_url = Some(url);
                }
                #[cfg(target_os = "macos")]
                if action == "host-trusted-refresh" {
                    if let Some(ref rt) = self.mac_rt {
                        let _ = rt.refresh_device_access(&mut self.state);
                    }
                }
                res
            }
            "host-paired-toggle" => {
                let id = payload.get("id").and_then(Value::as_str).unwrap_or("");
                let mut _next_enabled = true;
                if let Some(d) = self.state.host_settings.authorized_devices.iter_mut().find(|d| d.id == id) {
                    _next_enabled = payload.get("enabled").and_then(Value::as_bool).unwrap_or(!d.enabled);
                    d.enabled = _next_enabled;
                }
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let _ = rt.set_device_enabled(id, _next_enabled);
                }
                DispatchResult::ok(action, "已切换设备启用状态。")
            }
            "host-paired-revoke" => {
                let id = payload.get("id").and_then(Value::as_str).unwrap_or("");
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let _ = rt.unpair_device(id);
                }
                self.state.host_settings.authorized_devices.retain(|d| d.id != id);
                DispatchResult::ok(action, "已移除已配对设备。")
            }
            "host-paired-revoke-all" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let _ = rt.unpair_all_devices();
                }
                self.state.host_settings.authorized_devices.clear();
                DispatchResult::ok(action, "已清空所有已配对设备。")
            }
            "host-paired-trust" => {
                let raw = payload
                    .get("id")
                    .or_else(|| payload.get("value"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if raw.is_empty() {
                    return DispatchResult::err(action, "缺少设备标识。");
                }
                if !self.state.host_settings.has_password {
                    let msg = "请先设置主机访问密码，再将已配对设备设为永久信任。";
                    self.state.form_error = Some(msg.into());
                    return DispatchResult::err(action, msg);
                }
                let verified = payload
                    .get("passwordVerified")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let supplied_pwd = payload
                    .get("password")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                #[cfg(target_os = "macos")]
                if let (Some(ref rt), Some(pwd)) = (&self.mac_rt, supplied_pwd) {
                    if let Err(err) = rt.verify_password(pwd) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(action, err);
                    }
                } else if !verified {
                    let mut res =
                        DispatchResult::err(action, "授予永久信任前必须先验证主机连接密码。");
                    res.requires_password_verification = true;
                    self.state.form_error = Some(res.message.clone());
                    return res;
                }
                #[cfg(not(target_os = "macos"))]
                if !verified && supplied_pwd.is_none() {
                    let mut res =
                        DispatchResult::err(action, "授予永久信任前必须先验证主机连接密码。");
                    res.requires_password_verification = true;
                    self.state.form_error = Some(res.message.clone());
                    return res;
                }
                let clean = Self::strip_device_prefix(raw);
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.grant_device_trust(clean, &mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(action, err);
                    }
                    self.state.toast = Some("已将该设备设为永久信任".into());
                    return DispatchResult::ok(action, "已将该设备设为永久信任。");
                }
                if let Some(d) = self.state.host_settings.authorized_devices.iter_mut().find(|d| {
                    (!d.id.is_empty() && d.id == clean)
                        || (!d.paired_id.is_empty() && d.paired_id == clean)
                        || (!d.fingerprint.is_empty() && d.fingerprint.eq_ignore_ascii_case(clean))
                        || (!d.key.is_empty() && d.key == raw)
                }) {
                    d.trusted = true;
                }
                self.state.toast = Some("已将该设备设为永久信任".into());
                DispatchResult::ok(action, "已将该设备设为永久信任。")
            }
            "host-trusted-revoke" => {
                let raw = payload.get("id").and_then(Value::as_str).unwrap_or("").trim();
                if raw.is_empty() {
                    return DispatchResult::err(action, "缺少设备标识。");
                }
                let clean = Self::strip_device_prefix(raw);
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.revoke_trusted(clean, &mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(action, err);
                    }
                    return DispatchResult::ok(action, "已撤销信任，原有串流配对已保留。");
                }
                if let Some(d) = self.state.host_settings.authorized_devices.iter_mut().find(|d| {
                    (!d.fingerprint.is_empty() && d.fingerprint.eq_ignore_ascii_case(clean))
                        || (!d.id.is_empty() && d.id == clean)
                        || (!d.key.is_empty() && d.key == raw)
                }) {
                    // Preserves pairing while revoking passwordless trust (fixes Round 1 Bug 8!).
                    d.trusted = false;
                }
                DispatchResult::ok(action, "已撤销信任，原有串流配对已保留。")
            }
            "host-settings-cmd" | "host-settings-action" | "host-device-cmd" => {
                let cmd = payload.get("cmd").and_then(Value::as_str).unwrap_or("");
                if cmd == "disconnect-stream" {
                    #[cfg(target_os = "macos")]
                    if let Some(ref rt) = self.mac_rt {
                        if let Err(err) = rt.disconnect_session() {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                    self.state.host_settings.active_session_peer = None;
                    self.state.host_settings.active_stream_count = 0;
                    return DispatchResult::ok(cmd, "已断开当前主机串流会话。");
                }
                self.dispatch_live_or_host_cmd(cmd, payload)
            }
            _ => DispatchResult::err(action, format!("未知操作: {action}")),
        }
    }

    pub fn dispatch_live_or_host_cmd(&mut self, cmd: &str, payload: &Value) -> DispatchResult {
        let res = self.dispatch_live_or_host_cmd_inner(cmd, payload);
        self.state.sync_projections();
        res
    }

    fn dispatch_live_or_host_cmd_inner(&mut self, cmd: &str, payload: &Value) -> DispatchResult {
        match cmd {
            "set-auto-bitrate" => {
                self.state.live_stream.auto_bitrate = true;
                DispatchResult::ok(cmd, "已切换为自动码率。")
            }
            "set-bitrate" => {
                let kbps_u64 = payload
                    .get("val")
                    .or_else(|| payload.get("value"))
                    .and_then(|v| {
                        v.as_u64()
                            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                    })
                    .unwrap_or(20_000);
                let kbps = u32::try_from(kbps_u64).unwrap_or(u32::MAX);
                self.state.live_stream.auto_bitrate = false;
                self.state.live_stream.bitrate_kbps = kbps.clamp(500, self.state.live_stream.ceiling_kbps.max(500));
                DispatchResult::ok(cmd, format!("已设置固定码率 {} kbps。", self.state.live_stream.bitrate_kbps))
            }
            "toggle-mute" => {
                self.state.live_stream.muted = !self.state.live_stream.muted;
                DispatchResult::ok(cmd, "已切换静音状态。")
            }
            "toggle-mic" => {
                self.state.live_stream.mic_state = if self.state.live_stream.mic_state == "on" {
                    "off".into()
                } else {
                    "on".into()
                };
                DispatchResult::ok(cmd, "已切换麦克风共享。")
            }
            "toggle-cursor" => {
                self.state.live_stream.local_cursor = !self.state.live_stream.local_cursor;
                DispatchResult::ok(cmd, "已切换本地鼠标显示。")
            }
            "toggle-hud" => {
                self.state.live_stream.hud = !self.state.live_stream.hud;
                DispatchResult::ok(cmd, "已切换性能 HUD。")
            }
            "toggle-compact" => {
                self.state.live_stream.compact = !self.state.live_stream.compact;
                DispatchResult::ok(cmd, "已切换小窗模式。")
            }
            "toggle-fullscreen" => {
                self.state.live_stream.fullscreen = !self.state.live_stream.fullscreen;
                DispatchResult::ok(cmd, "已切换全屏模式。")
            }
            "toggle-super-screen" => {
                let next = !self.state.live_stream.windows_super_screen.unwrap_or(false);
                self.state.live_stream.windows_super_screen = Some(next);
                DispatchResult::ok(cmd, "已切换超级屏幕状态。")
            }
            "capture-output" => {
                let key = payload
                    .get("val")
                    .or_else(|| payload.get("value"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                for o in &mut self.state.live_stream.outputs {
                    o.capture = o.key == key;
                }
                DispatchResult::ok(cmd, "已切换采集屏幕。")
            }
            "create-virtual" | "create-vdd" => {
                let fps_u64 = payload.get("fps").and_then(Value::as_u64).unwrap_or(144);
                let Ok(fps) = u32::try_from(fps_u64) else {
                    return DispatchResult::err(cmd, "虚拟显示器刷新率必须在 24–240 Hz 之间。");
                };
                if !(24..=240).contains(&fps) {
                    return DispatchResult::err(cmd, "虚拟显示器刷新率必须在 24–240 Hz 之间。");
                }
                let next_id = self
                    .state
                    .host_settings
                    .virtual_displays
                    .iter()
                    .map(|v| v.id)
                    .max()
                    .map_or(10, |m| m.saturating_add(1));
                self.state.host_settings.virtual_displays.push(VirtualDisplayEntry {
                    id: next_id,
                    width: 1920,
                    height: 1080,
                    fps,
                });
                self.state.live_stream.outputs.push(LiveOutput {
                    key: format!("{next_id:064x}"),
                    name: format!("虚拟屏幕 {next_id}"),
                    active: true,
                    is_virtual: true,
                    capture: false,
                    capture_allowed: true,
                    remove_allowed: true,
                });
                DispatchResult::ok(cmd, format!("已创建虚拟屏幕 #{next_id} ({fps}Hz)。"))
            }
            "remove-virtual" | "remove-vdd" => {
                let key = payload
                    .get("val")
                    .or_else(|| payload.get("value"))
                    .and_then(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .or_else(|| v.as_u64().map(|n| n.to_string()))
                    })
                    .unwrap_or_default();
                let key = key.trim();
                let id_opt = key.parse::<u32>().ok().or_else(|| {
                    let trimmed_hex = key.trim_start_matches('0');
                    if key.len() == 64 && !trimmed_hex.is_empty() {
                        u32::from_str_radix(trimmed_hex, 16).ok()
                    } else {
                        None
                    }
                });
                if let Some(id_num) = id_opt {
                    let hex_key = format!("{id_num:064x}");
                    self.state
                        .live_stream
                        .outputs
                        .retain(|o| o.key != key && !o.key.eq_ignore_ascii_case(&hex_key));
                    self.state
                        .host_settings
                        .virtual_displays
                        .retain(|v| v.id != id_num);
                } else if !key.is_empty() {
                    self.state.live_stream.outputs.retain(|o| o.key != key);
                }
                DispatchResult::ok(cmd, "已移除虚拟屏幕。")
            }
            "disconnect-stream" => {
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    rt.stop_stream();
                }
                self.state.live_stream.active = false;
                self.state.live_stream.available = false;
                if self.state.modal.as_deref() == Some("live-stream") {
                    self.state.modal = None;
                }
                DispatchResult::ok(cmd, "已断开串流。")
            }
            "toggle-autostart" => {
                let next = payload
                    .get("flag")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.state.host_settings.auto_start);
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.set_auto_start(next) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(cmd, err);
                    }
                }
                self.state.host_settings.auto_start = next;
                DispatchResult::ok(cmd, "已切换开机自启。")
            }
            "toggle-silentstart" => {
                self.state.host_settings.silent_start = payload
                    .get("flag")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.state.host_settings.silent_start);
                DispatchResult::ok(cmd, "已切换静默启动。")
            }
            "toggle-public-direct" => {
                let next = payload
                    .get("flag")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.state.host_settings.invite_enabled);
                if next && !self.state.host_settings.has_password {
                    let msg = "未设置主机连接密码，无法开启公网 P2P 直连，请先在「安全」页设置连接密码。";
                    self.state.host_settings.allow_public_direct = false;
                    self.state.host_settings.public_direct = false;
                    self.state.host_settings.invite_enabled = false;
                    self.state.form_error = Some(msg.into());
                    self.state.toast = Some(msg.into());
                    return DispatchResult::err(cmd, msg);
                }
                self.state.host_settings.allow_public_direct = next;
                self.state.host_settings.public_direct = next;
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    let op = if next {
                        rt.create_invite(&mut self.state)
                    } else {
                        rt.revoke_invite(&mut self.state)
                    };
                    if let Err(err) = op {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(cmd, err);
                    }
                    if !next && self.state.modal.as_deref() == Some("host-invite") {
                        self.state.modal = None;
                    }
                    return DispatchResult::ok(cmd, "已切换跨网 P2P 邀请。");
                }
                self.state.host_settings.invite_enabled = next;
                if next {
                    if self.state.host_settings.invite_link.is_none() {
                        let primary = self.state.primary_rendezvous_server();
                        self.state.host_settings.invite_link =
                            Some(invite_join_url(&primary, &Uuid::new_v4().to_string()));
                    }
                } else {
                    self.state.host_settings.invite_link = None;
                    if self.state.modal.as_deref() == Some("host-invite") {
                        self.state.modal = None;
                    }
                }
                DispatchResult::ok(cmd, "已切换跨网 P2P 邀请。")
            }
            "toggle-session-guardian" => {
                let next = payload
                    .get("flag")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.state.host_settings.session_guardian);
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let _ = rt.set_session_guardian(next);
                }
                self.state.host_settings.session_guardian = next;
                DispatchResult::ok(cmd, "已切换会话守护。")
            }
            "toggle-openssh" => {
                self.state.host_settings.open_ssh_running = !self.state.host_settings.open_ssh_running;
                self.state.host_settings.open_ssh_enabled = self.state.host_settings.open_ssh_running;
                DispatchResult::ok(cmd, "已切换 OpenSSH 设置。")
            }
            "toggle-device" => {
                let raw = payload
                    .get("id")
                    .or_else(|| payload.get("value"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if raw.is_empty() {
                    return DispatchResult::err(cmd, "缺少设备标识。");
                }
                let clean = Self::strip_device_prefix(raw);
                let mut _next_enabled = true;
                if let Some(d) = self.state.host_settings.authorized_devices.iter_mut().find(|d| {
                    (!d.id.is_empty() && d.id == clean)
                        || (!d.paired_id.is_empty() && d.paired_id == clean)
                        || (!d.key.is_empty() && d.key == raw)
                }) {
                    _next_enabled = payload.get("flag").and_then(Value::as_bool).unwrap_or(!d.enabled);
                    d.enabled = _next_enabled;
                }
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let _ = rt.set_device_enabled(clean, _next_enabled);
                }
                DispatchResult::ok(cmd, "已切换设备状态。")
            }
            "remove-device" => {
                let raw = payload
                    .get("id")
                    .or_else(|| payload.get("value"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if raw.is_empty() {
                    return DispatchResult::err(cmd, "缺少设备标识。");
                }
                let clean = Self::strip_device_prefix(raw);
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let _ = rt.unpair_device(clean);
                }
                self.state.host_settings.authorized_devices.retain(|d| {
                    !((!d.id.is_empty() && d.id == clean)
                        || (!d.key.is_empty() && d.key == raw)
                        || (!d.paired_id.is_empty() && d.paired_id == clean)
                        || (!d.fingerprint.is_empty() && d.fingerprint.eq_ignore_ascii_case(clean)))
                });
                DispatchResult::ok(cmd, "已移除设备。")
            }
            "save-host-port" => {
                if payload.get("flag").and_then(Value::as_bool) == Some(false) {
                    #[cfg(target_os = "macos")]
                    if self.mac_rt.is_some() {
                        if self.state.host_settings.running {
                            let msg = "停止主机后才能更改串流端口。";
                            self.state.form_error = Some(msg.into());
                            return DispatchResult::err(cmd, msg);
                        }
                        if let Err(err) = crate::mac_runtime::write_host_port(
                            &crate::mac_runtime::host_profile_dir(),
                            None,
                        ) {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                    self.state.host_settings.custom_port_enabled = false;
                    self.state.host_settings.custom_port = None;
                    self.state.host_settings.port = 48989;
                    return DispatchResult::ok(cmd, "已恢复默认主机端口 48989。");
                }
                let port = payload
                    .get("port")
                    .and_then(Value::as_u64)
                    .or_else(|| {
                        payload
                            .get("value")
                            .and_then(Value::as_str)
                            .and_then(|s| s.trim().parse::<u64>().ok())
                    })
                    .unwrap_or(0);
                if port > u16::MAX as u64 || !Self::host_port_valid(port as u16) {
                    let msg = "请输入 1029–65514 之间且与 PiuLink 服务无冲突的端口。";
                    self.state.form_error = Some(msg.into());
                    return DispatchResult::err(cmd, msg);
                }
                let p = port as u16;
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    if self.state.host_settings.running {
                        let msg = "停止主机后才能更改串流端口。";
                        self.state.form_error = Some(msg.into());
                        return DispatchResult::err(cmd, msg);
                    }
                    if let Err(err) = crate::mac_runtime::write_host_port(
                        &crate::mac_runtime::host_profile_dir(),
                        (p != 48989).then_some(p),
                    ) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(cmd, err);
                    }
                }
                self.state.host_settings.port = p;
                self.state.host_settings.custom_port_enabled = p != 48989;
                self.state.host_settings.custom_port = (p != 48989).then_some(p);
                DispatchResult::ok(cmd, format!("已应用主机端口 {port}。"))
            }
            "set-password" => {
                let flag = payload.get("flag").and_then(Value::as_bool);
                let enabled = flag.unwrap_or(true);
                let pwd = payload
                    .get("password")
                    .or_else(|| payload.get("value"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if enabled && !(flag == Some(true) && pwd.is_empty() && self.state.host_settings.password_hash_set) {
                    if !Self::valid_host_password(pwd) {
                        let msg = "连接密码需为 8–128 位有效字符，且不能全为空白或包含控制字符。";
                        self.state.form_error = Some(msg.into());
                        return DispatchResult::err(cmd, msg);
                    }
                    self.state.host_settings.password_hash_set = true;
                } else if !pwd.is_empty() {
                    if !Self::valid_host_password(pwd) {
                        let msg = "连接密码需为 8–128 位有效字符，且不能全为空白或包含控制字符。";
                        self.state.form_error = Some(msg.into());
                        return DispatchResult::err(cmd, msg);
                    }
                    self.state.host_settings.password_hash_set = true;
                }
                self.state.host_settings.password_enabled = enabled;
                self.state.host_settings.has_password =
                    self.state.host_settings.password_enabled && self.state.host_settings.password_hash_set;
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let pwd_opt = if pwd.is_empty() { None } else { Some(pwd) };
                    if let Err(err) = rt.save_device_access(enabled, pwd_opt, &mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(cmd, err);
                    }
                }
                DispatchResult::ok(cmd, "已更新主机连接密码设置。")
            }
            "set-mode" | "select-mode" => {
                let spec = payload
                    .get("mode")
                    .or_else(|| payload.get("value"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let Some((w, h, fps)) = Self::parse_live_mode(spec) else {
                    self.state.form_error = Some("画面分辨率或帧率格式无效。".into());
                    return DispatchResult::err(cmd, "画面分辨率或帧率格式无效。");
                };
                self.state.live_stream.current_width = w;
                self.state.live_stream.current_height = h;
                if let Some(f) = fps {
                    self.state.live_stream.current_fps = f;
                }
                DispatchResult::ok(cmd, format!("已切换串流模式 {w}x{h}@{}。", self.state.live_stream.current_fps))
            }
            "set-language" => {
                if let Some(lang) = payload.get("value").and_then(Value::as_str) {
                    self.state.host_settings.host_language = lang.to_owned();
                    self.state.prefs.insert("language".into(), Value::String(lang.to_owned()));
                }
                DispatchResult::ok(cmd, "已更新界面语言。")
            }
            "toggle-super-screen-isolate" => {
                let next = payload
                    .get("flag")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.state.host_settings.super_screen_isolate);
                self.state.host_settings.super_screen_isolate = next;
                self.state.toast = Some(if next { "已开启超级屏隔离" } else { "已关闭超级屏隔离" }.into());
                DispatchResult::ok(cmd, "已切换超级屏隔离。")
            }
            "toggle-idle-10hz" => {
                let next = payload
                    .get("flag")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.state.host_settings.idle_low_fps);
                self.state.host_settings.idle_low_fps = next;
                self.state.toast = Some(if next { "已开启静态 10Hz 降帧" } else { "已关闭静态 10Hz 降帧" }.into());
                DispatchResult::ok(cmd, "已切换静态 10Hz 降帧。")
            }
            "toggle-unlock-agent" => {
                let next = payload
                    .get("flag")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.state.host_settings.unlock_agent_enabled);
                self.state.host_settings.unlock_agent_enabled = next;
                self.state.toast = Some(if next { "已开启锁屏无感唤醒代理" } else { "已关闭锁屏无感唤醒代理" }.into());
                DispatchResult::ok(cmd, "已切换锁屏无感唤醒代理。")
            }
            "toggle-awdl-suppress" => {
                let next = payload
                    .get("flag")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.state.host_settings.awdl_suppress_enabled);
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    match rt.set_awdl_suppress(next) {
                        Ok(applied) => {
                            self.state.host_settings.awdl_suppress_enabled = applied;
                            self.state.toast = Some(
                                if applied {
                                    "已开启 Wi-Fi 低抖动（串流期间暂停 AWDL，断开自动恢复）"
                                } else {
                                    "已关闭 Wi-Fi 低抖动并恢复 AWDL"
                                }
                                .into(),
                            );
                            return DispatchResult::ok(cmd, "已切换 Wi-Fi 低抖动模式。");
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            self.state.toast = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                }
                self.state.host_settings.awdl_suppress_enabled = next;
                DispatchResult::ok(cmd, "已切换 Wi-Fi 低抖动模式。")
            }
            "set-encoder" => {
                let enc = payload
                    .get("value")
                    .or_else(|| payload.get("val"))
                    .and_then(Value::as_str)
                    .unwrap_or("auto");
                self.state.host_settings.hardware_encoder = enc.to_owned();
                self.state.toast = Some(format!("硬件编码已切换为 {enc}"));
                DispatchResult::ok(cmd, "已切换硬件编码器。")
            }
            "set-audio-route" => {
                let route = payload
                    .get("value")
                    .or_else(|| payload.get("val"))
                    .and_then(Value::as_str)
                    .unwrap_or("auto-surround");
                self.state.host_settings.audio_route = route.to_owned();
                DispatchResult::ok(cmd, "已更新音频路由。")
            }
            "set-default-display" => {
                let disp = payload
                    .get("value")
                    .or_else(|| payload.get("val"))
                    .and_then(Value::as_str)
                    .unwrap_or("DISPLAY1 · 2560×1440");
                self.state.host_settings.default_display = disp.to_owned();
                DispatchResult::ok(cmd, "已更新默认显示器。")
            }
            "view-current-password" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    match rt.reveal_device_access_password() {
                        Ok(pwd) => {
                            let msg = format!("当前主机密码：{pwd}");
                            self.state.status = msg.clone();
                            return DispatchResult::ok(cmd, msg);
                        }
                        Err(err) => return DispatchResult::err(cmd, err),
                    }
                }
                DispatchResult::ok(cmd, format!("已执行主机命令 {cmd}。"))
            }
            "open-logs" | "open-inbox" => {
                #[allow(unused_mut)]
                let mut res = DispatchResult::ok(cmd, format!("已执行主机命令 {cmd}。"));
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
                    let dir = if cmd == "open-logs" {
                        format!("file://{home}/Library/Logs/PiuLink")
                    } else {
                        format!("file://{home}/Downloads/PiuLink")
                    };
                    res.external_url = Some(dir);
                }
                res
            }
            "refresh" | "recheck-permissions" => {
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    rt.refresh_on_wake(&mut self.state);
                }
                DispatchResult::ok(cmd, "已刷新主机状态与系统权限。")
            }
            "open-console" => {
                let https_port = self.state.host_settings.port.saturating_add(1);
                let url = format!("https://127.0.0.1:{https_port}/");
                self.state.last_external_url = Some(url.clone());
                let mut res = DispatchResult::ok(cmd, "已打开本机控制台。");
                res.external_url = Some(url);
                res
            }
            "open-screen-access" => {
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    let allowed = rt.check_screen_access(true, &mut self.state);
                    if allowed {
                        let mut res = DispatchResult::ok(cmd, "屏幕录制权限已授权。");
                        res.permission_guide = Some("close".into());
                        self.state.toast = Some("屏幕录制权限已授权。".into());
                        return res;
                    }
                }
                let url = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
                self.state.last_external_url = Some(url.into());
                let mut res = DispatchResult::ok(
                    cmd,
                    "已打开录屏设置与拖拽引导窗，请将 PiuLink 拖入列表并开启开关。",
                );
                res.external_url = Some(url.into());
                res.permission_guide = Some("screen".into());
                res
            }
            "request-input-access" => {
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    let allowed = rt.check_input_access(true, &mut self.state);
                    if allowed {
                        let mut res = DispatchResult::ok(cmd, "辅助功能权限已授权。");
                        res.permission_guide = Some("close".into());
                        self.state.toast = Some("辅助功能权限已授权。".into());
                        return res;
                    }
                }
                let url = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
                self.state.last_external_url = Some(url.into());
                let mut res = DispatchResult::ok(
                    cmd,
                    "已打开辅助功能设置与拖拽引导窗，请将 PiuLink 拖入列表并开启开关。",
                );
                res.external_url = Some(url.into());
                res.permission_guide = Some("accessibility".into());
                res
            }
            "mic-settings" => {
                let url = "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone";
                self.state.last_external_url = Some(url.into());
                let mut res = DispatchResult::ok(cmd, "已打开麦克风权限设置。");
                res.external_url = Some(url.into());
                res
            }
            "saveRendezvousServers" | "save-rendezvous-servers" => {
                self.handle_save_rendezvous_servers(cmd, payload)
            }
            "resetRendezvousServers" | "reset-rendezvous-servers" => {
                self.apply_rendezvous_servers_action(cmd, default_rendezvous_servers(), true)
            }
            "send-files" => self.dispatch_mac_action("host-send-files", payload),
            _ => DispatchResult::err(cmd, format!("未知子命令: {cmd}")),
        }
    }

    /// Dispatches EVERY iOS PLMatteWebActions command (all 27 iOS commands).
    pub fn dispatch_ios_command(&mut self, command: &str, payload: &Value) -> DispatchResult {
        let res = self.dispatch_ios_command_inner(command, payload);
        self.state.sync_projections();
        res
    }

    fn dispatch_ios_command_inner(&mut self, command: &str, payload: &Value) -> DispatchResult {
        self.state.form_error = None;
        match command {
            "selectHost" => self.dispatch_mac_action("select", payload),
            "addManual" => self.dispatch_mac_action("save-new", payload),
            "scanQr" => {
                self.state.modal = Some("scanQr".into());
                DispatchResult::ok(command, "已打开扫码界面。")
            }
            "refreshDiscovery" => {
                self.state.status = "正在扫描局域网主机…".into();
                DispatchResult::ok(command, "已刷新局域网发现。")
            }
            "connectDesktop" | "launchApp" => {
                if self.state.awaiting_access {
                    return DispatchResult::err(command, "正在等待访问授权。");
                }
                let Some(dev_id) = self.device_by_id_or_selected(payload).map(|d| d.id.clone()) else {
                    return DispatchResult::err(command, "未选中主机。");
                };
                self.state.selected_device_id = Some(dev_id);
                self.state.connecting = true;
                self.state.live_stream.active = true;
                self.state.live_stream.available = true;
                self.state.connecting = false;
                DispatchResult::ok(command, "已发起 iOS 串流。")
            }
            "cancelConnect" => {
                // Always clears awaiting_access and prompt (eliminates Round 3 Bug 39 deadlock!).
                self.state.connecting = false;
                self.state.awaiting_access = false;
                self.state.prompt = None;
                DispatchResult::ok(command, "已取消连接。")
            }
            "cancelPairing" => {
                self.state.pairing_in_progress = false;
                self.state.awaiting_access = false;
                self.state.prompt = None;
                DispatchResult::ok(command, "已取消配对。")
            }
            "loadApps" => DispatchResult::ok(command, "已加载应用列表。"),
            "quitRunningApp" => {
                self.state.live_stream.active = false;
                self.state.live_stream.available = false;
                DispatchResult::ok(command, "已结束远端运行中的应用。")
            }
            "setRemark" => self.dispatch_mac_action("save-remark", payload),
            "removeComputer" => {
                // Clears device, invite link, AND access marker (eliminates Round 2 Bug 6!).
                let Some(id) = payload
                    .get("id")
                    .or_else(|| payload.get("uuid"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .or_else(|| self.state.selected_device_id.clone())
                else {
                    return DispatchResult::err(command, "未选中主机。");
                };
                let removing_selected = self
                    .state
                    .selected_device_id
                    .as_deref()
                    .is_some_and(|sel| sel.eq_ignore_ascii_case(&id));
                self.state.devices.retain(|d| !d.id.eq_ignore_ascii_case(&id));
                if removing_selected {
                    self.state.selected_device_id = self.state.devices.first().map(|d| d.id.clone());
                    self.state.connecting = false;
                    self.state.awaiting_access = false;
                    self.state.pairing_in_progress = false;
                    self.state.prompt = None;
                    self.state.live_stream.active = false;
                    self.state.live_stream.available = false;
                }
                DispatchResult::ok(command, "已删除主机并清除关联邀请与访问标记。")
            }
            "wakeComputer" => self.dispatch_mac_action("wake", payload),
            "openSsh" => self.dispatch_mac_action("ssh", payload),
            "sendFile" => {
                self.state.status = "已打开 iOS 文件发送器。".into();
                DispatchResult::ok(command, "已打开文件发送器。")
            }
            "requestOwnerApproval" => {
                self.state.awaiting_access = true;
                let host_name = self
                    .state
                    .selected
                    .as_ref()
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| "主机".into());
                let fingerprint = payload
                    .get("fingerprint")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                if let Some(ref mut prompt) = self.state.prompt {
                    prompt.waiting = true;
                    prompt.can_request_owner = false;
                    if !fingerprint.is_empty() {
                        prompt.fingerprint = fingerprint;
                    }
                    if prompt.remaining_attempts.is_none() {
                        prompt.remaining_attempts = Some(3);
                    }
                } else {
                    self.state.prompt = Some(crate::state::PromptState {
                        title: "连接确认".into(),
                        waiting: true,
                        host: host_name,
                        fingerprint,
                        message: "正在等待主机端点击确认…".into(),
                        can_request_owner: false,
                        confirm: "使用密码连接".into(),
                        error: None,
                        remaining_attempts: Some(3),
                    });
                }
                DispatchResult::ok(command, "已向主机请求机主批准。")
            }
            "submitAccessPassword" => {
                let pwd = payload.get("password").and_then(Value::as_str).unwrap_or("");
                if pwd.is_empty() {
                    if let Some(ref mut prompt) = self.state.prompt {
                        prompt.error = Some("请输入主机连接密码".into());
                    }
                    return DispatchResult::err(command, "请输入连接密码。");
                }
                let rejected = payload
                    .get("rejected")
                    .or_else(|| payload.get("wrongPassword"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if rejected {
                    let prev_remaining = self
                        .state
                        .prompt
                        .as_ref()
                        .and_then(|p| p.remaining_attempts)
                        .unwrap_or(3);
                    let next_remaining = prev_remaining.saturating_sub(1);
                    if next_remaining == 0 {
                        self.state.awaiting_access = false;
                        self.state.connecting = false;
                        self.state.pairing_in_progress = false;
                        self.state.prompt = None;
                        let msg = "密码连续错误 3 次，已退出本次连接";
                        self.state.toast = Some(msg.into());
                        return DispatchResult::err(command, msg);
                    }
                    let msg = format!("密码错误（还可重试 {next_remaining} 次）");
                    self.state.awaiting_access = true;
                    if let Some(ref mut prompt) = self.state.prompt {
                        prompt.waiting = true;
                        prompt.error = Some(msg.clone());
                        prompt.remaining_attempts = Some(next_remaining);
                    } else {
                        let host_name = self
                            .state
                            .selected
                            .as_ref()
                            .map(|d| d.name.clone())
                            .unwrap_or_else(|| "主机".into());
                        self.state.prompt = Some(crate::state::PromptState {
                            title: "连接确认".into(),
                            waiting: true,
                            host: host_name,
                            fingerprint: String::new(),
                            message: "正在等待主机端点击确认…".into(),
                            can_request_owner: false,
                            confirm: "使用密码连接".into(),
                            error: Some(msg.clone()),
                            remaining_attempts: Some(next_remaining),
                        });
                    }
                    return DispatchResult::err(command, msg);
                }
                self.state.awaiting_access = false;
                self.state.prompt = None;
                DispatchResult::ok(command, "已提交连接密码。")
            }
            "setPref" => {
                if let Some(key) = payload.get("key").and_then(Value::as_str) {
                    let val = payload.get("value").cloned().unwrap_or(Value::Null);
                    match key {
                        "matte_theme" => {
                            if let Some(t) = val.as_str() {
                                if matches!(t, "light" | "dark" | "system") {
                                    self.state.theme = t.to_owned();
                                }
                            }
                        }
                        "matte_transparent" => {
                            if let Some(v) = val.as_bool() {
                                self.state.user_transparent = v;
                            }
                        }
                        "matte_reduced_motion" => {
                            if let Some(v) = val.as_bool() {
                                self.state.user_reduced_motion = v;
                            }
                        }
                        "list_resolution" => {
                            if let Some(v) = val.as_str() {
                                self.state.stream.resolution = v.to_owned();
                            }
                        }
                        "list_fps" => {
                            if let Some(v) = val.as_str() {
                                self.state.stream.fps = v.to_owned();
                            } else if let Some(n) = val.as_u64() {
                                self.state.stream.fps = n.to_string();
                            }
                        }
                        "seekbar_bitrate_kbps" => {
                            if let Some(n) = val.as_u64().and_then(|n| u32::try_from(n).ok()) {
                                self.state.stream.bitrate = n.clamp(500, 150_000);
                            }
                        }
                        "video_format" => {
                            if let Some(v) = val.as_str() {
                                self.state.stream.codec = v.to_owned();
                            }
                        }
                        "checkbox_enable_hdr" => {
                            if let Some(v) = val.as_bool() {
                                self.state.stream.hdr = v;
                            }
                        }
                        "list_color_range" => {
                            if let Some(v) = val.as_str() {
                                self.state.stream.color_range = v.to_owned();
                            }
                        }
                        _ => {}
                    }
                    self.state.prefs.insert(key.to_owned(), val);
                }
                DispatchResult::ok(command, "已保存偏好设置。")
            }
            "openExternalUrl" => {
                let url = payload.get("url").and_then(Value::as_str).unwrap_or("");
                if !(url.starts_with("https://") || url.starts_with("http://")) {
                    return DispatchResult::err(command, "外部链接协议无效。");
                }
                self.state.last_external_url = Some(url.to_owned());
                let mut res = DispatchResult::ok(command, "已打开外部链接。");
                res.external_url = Some(url.to_owned());
                res
            }
            "saveRendezvousServers" => {
                self.handle_save_rendezvous_servers(command, payload)
            }
            "resetRendezvousServers" => {
                self.apply_rendezvous_servers_action(command, default_rendezvous_servers(), true)
            }
            "openAssistant" | "openDeviceRoutes" | "openFullSettings" | "openHistory"
            | "openLogs" | "openSetupWizard" | "openTailscale" | "openUpdates" => {
                self.state.modal = Some(command.to_owned());
                DispatchResult::ok(command, format!("已打开 {command}。"))
            }
            _ => DispatchResult::err(command, format!("未知 iOS 命令: {command}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::DiscoveredHost;

    #[test]
    fn save_found_and_save_new_deduplicate_by_address_invite_and_host_id() {
        let mut ctrl = AppleAppController::new(true);
        ctrl.state.discovered.push(DiscoveredHost {
            name: "Studio Mac".into(),
            address: "192.168.1.41:48989".into(),
        });

        let r1 = ctrl.dispatch_mac_action("save-found", &serde_json::json!({"index": 0}));
        assert!(r1.ok);
        assert_eq!(ctrl.state.devices.len(), 1);
        let id1 = ctrl.state.devices[0].id.clone();

        // Saving the same LAN address via save-new merges instead of creating a duplicate.
        let r2 = ctrl.dispatch_mac_action(
            "save-new",
            &serde_json::json!({"name": "Studio Mac", "address": "192.168.1.41", "port": "48989"}),
        );
        assert!(r2.ok);
        assert_eq!(ctrl.state.devices.len(), 1);
        assert_eq!(ctrl.state.devices[0].id, id1);

        // Saving an invite link with the same hostId merges into the existing device.
        let invite_url = format!(
            "https://relay.example/piulink/join#room123.{id1}.ABCDEF.secret999"
        );
        let r3 = ctrl.dispatch_mac_action(
            "save-new",
            &serde_json::json!({ "name": "Studio Mac", "address": invite_url }),
        );
        assert!(r3.ok);
        assert_eq!(ctrl.state.devices.len(), 1);
        assert!(ctrl.state.devices[0].invite);
        assert_eq!(ctrl.state.devices[0].address, "192.168.1.41:48989");
        assert!(ctrl.state.devices[0].invite_link.is_some());
    }
}
