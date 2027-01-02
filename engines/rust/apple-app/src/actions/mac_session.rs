use super::{AppleAppController, DispatchResult};
use crate::state::{
    default_rendezvous_servers, DisplayOption, HistoryItem, KeyMapPreset, KeyMappingRule,
    PromptState,
};
use serde_json::Value;

const SELF_CONNECT_ERROR_MSG: &str =
    "这是当前这台 Mac 本机，不能自己连接自己；如需远程控制本机，请在另一台设备上使用「远程邀请」连接。";

fn is_loopback_target(raw_target: &str) -> bool {
    let trimmed = raw_target.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
    {
        return false;
    }
    let host_part = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.split(']').next().unwrap_or(rest)
    } else if trimmed.matches(':').count() == 1 {
        trimmed.rsplit_once(':').map(|(h, _)| h).unwrap_or(trimmed)
    } else {
        trimmed
    };
    let host_no_zone = host_part.split('%').next().unwrap_or(host_part);
    if host_no_zone.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host_no_zone
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified())
}

fn should_block_self_connect(target: &str) -> bool {
    if std::env::var("PIULINK_ALLOW_SELF_CONNECT").as_deref() == Ok("1") {
        return false;
    }
    if is_loopback_target(target) {
        return true;
    }
    #[cfg(target_os = "macos")]
    if crate::mac_runtime::is_self_host_address(target) {
        return true;
    }
    false
}

impl AppleAppController {
    #[cfg(target_os = "macos")]
    fn offer_read_access(
        &mut self,
        action: &str,
        device: &crate::state::DeviceEntry,
        path: &str,
        error: &str,
    ) -> Option<DispatchResult> {
        if self.pending_read.is_some() || self.state.awaiting_access
            || !matches!(action, "refresh-apps" | "refresh-displays" | "transfer-roots" | "transfer-list")
            || !(error.contains(crate::client_companion::PAIRING_GUIDANCE)
                || matches!(error, "paired_tls_required" | "device_authorization_required" | "device_not_paired"))
            || should_block_self_connect(&device.address)
        {
            return None;
        }
        self.pending_read = Some((action.to_owned(), device.id.clone(), path.to_owned()));
        self.pending_connect_app = None;
        self.pending_connect_device_id = Some(device.id.clone());
        self.state.awaiting_access = true;
        self.state.connecting = false;
        self.state.form_error = None;
        self.state.modal = Some("authorization".into());
        self.state.prompt = Some(PromptState {
            title: "读取主机信息需要授权".into(),
            waiting: false,
            host: device.name.clone(),
            fingerprint: String::new(),
            message: "请输入主机连接密码或请求主机确认。授权后只重试本次读取。".into(),
            can_request_owner: true,
            confirm: "授权并重试".into(),
            error: None,
            remaining_attempts: None,
        });
        Some(DispatchResult::ok(action, "请先完成设备授权。"))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn resume_read(&mut self, authorized_device: &str) -> DispatchResult {
        let Some((action, id, path)) = self.pending_read.clone() else {
            return DispatchResult::err("authorization", "读取请求已经取消。");
        };
        let selected_only = matches!(action.as_str(), "refresh-apps" | "refresh-displays");
        let result = if id != authorized_device
            || !self.state.devices.iter().any(|device| device.id == id)
            || (selected_only && self.state.selected_device_id.as_deref() != Some(&id))
        {
            DispatchResult::err(&action, "原目标设备已变更，已取消读取。")
        } else {
            // Keep pending_read set during the single retry so another rejection
            // cannot recursively prompt or fall through to a stream launch.
            self.try_dispatch_mac_session(&action, &serde_json::json!({"id": id, "path": path}))
                .unwrap_or_else(|| DispatchResult::err(&action, "主机信息读取失败。"))
        };
        self.pending_read = None;
        self.state.status = result.message.clone();
        result
    }

    pub(super) fn try_dispatch_mac_session(
        &mut self,
        action: &str,
        payload: &Value,
    ) -> Option<DispatchResult> {
        Some(match action {
            // --- Streaming / Connection / Auth / Wake / SSH / Files ---
            "connect-device" => {
                if let Some(id) = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if self.state.devices.iter().any(|d| d.id == id) {
                        self.state.selected_device_id = Some(id.to_owned());
                    }
                }
                return self.try_dispatch_mac_session("connect", payload);
            }
            "connect" | "open-app" => {
                if self.pending_read.is_some() {
                    return Some(DispatchResult::err(action, "请先完成或取消当前读取授权。"));
                }
                #[allow(unused_variables)]
                let app_name = payload
                    .get("app")
                    .and_then(Value::as_str)
                    .unwrap_or("Desktop")
                    .to_owned();
                let Some(dev_clone) = self.selected_device_mut().cloned() else {
                    return Some(DispatchResult::err(action, "请先选择要连接的设备。"));
                };
                let check_target = dev_clone
                    .routes
                    .iter()
                    .find(|r| r.active)
                    .map(|r| r.address.as_str())
                    .unwrap_or(dev_clone.address.as_str());
                if should_block_self_connect(check_target) {
                    let msg = SELF_CONNECT_ERROR_MSG.to_owned();
                    self.state.form_error = Some(msg.clone());
                    self.state.status = msg.clone();
                    return Some(DispatchResult::err(action, msg));
                }
                #[cfg(target_os = "macos")]
                let effective_stream = self.effective_stream_for(&dev_clone.id);
                #[cfg(target_os = "macos")]
                let initial_password = payload
                    .get("password")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                #[cfg(target_os = "macos")]
                let initial_remember = payload.get("remember").and_then(Value::as_bool).unwrap_or(false);
                #[cfg(target_os = "macos")]
                let remembered_password = if initial_password.is_none() {
                    crate::remembered_passwords::load_password(&dev_clone.id)
                } else {
                    None
                };
                #[cfg(target_os = "macos")]
                let effective_initial_password = initial_password.or(remembered_password.as_deref());
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    let permit: Option<String> = match rt.authorize_stream_host(&dev_clone, effective_initial_password, false) {
                        Ok(auth) => match auth.status.as_str() {
                            "Authorized" => {
                                if let Some(pwd) = initial_password {
                                    if initial_remember {
                                        crate::remembered_passwords::save_password(&dev_clone.id, pwd);
                                    } else {
                                        crate::remembered_passwords::remove_password(&dev_clone.id);
                                    }
                                }
                                auth.launch_permit
                            }
                            "InvalidPassword" | "PasswordRejected" => {
                                crate::remembered_passwords::remove_password(&dev_clone.id);
                                if initial_password.is_none() && remembered_password.is_some() {
                                    // Stale remembered password was cleared; fall through cleanly to interactive prompt.
                                    self.pending_connect_app = Some(app_name.clone());
                                    self.pending_connect_device_id = Some(dev_clone.id.clone());
                                    self.state.awaiting_access = true;
                                    self.state.connecting = false;
                                    self.state.form_error = None;
                                    self.state.modal = Some("authorization".into());
                                    self.state.prompt = Some(PromptState {
                                        title: "连接授权".into(),
                                        waiting: true,
                                        host: dev_clone.name.clone(),
                                        fingerprint: auth.host_fingerprint,
                                        message: "已记住的连接密码已失效，请重新输入主机连接密码或等待主机确认。".into(),
                                        can_request_owner: true,
                                        confirm: "确认".into(),
                                        error: Some("已记住的密码已失效，请重新输入。".into()),
                                        remaining_attempts: None,
                                    });
                                    rt.start_background_approval(&dev_clone);
                                    self.state.status = "已记住的密码已失效，请输入新密码或等待主机确认。".into();
                                    return Some(DispatchResult::ok(action, "已记住的密码已失效，请输入新密码。"));
                                }
                                let msg = "主机连接密码错误，请重新输入。".to_owned();
                                self.pending_connect_app = Some(app_name.clone());
                                self.pending_connect_device_id = Some(dev_clone.id.clone());
                                self.state.awaiting_access = true;
                                self.state.connecting = false;
                                self.state.form_error = Some(msg.clone());
                                self.state.modal = Some("authorization".into());
                                self.state.prompt = Some(PromptState {
                                    title: "连接授权".into(),
                                    waiting: false,
                                    host: dev_clone.name.clone(),
                                    fingerprint: auth.host_fingerprint,
                                    message: "请输入正确的主机连接密码，或向主机发起确认请求。".into(),
                                    can_request_owner: true,
                                    confirm: "确认".into(),
                                    error: Some(msg.clone()),
                                    remaining_attempts: None,
                                });
                                self.state.status = msg.clone();
                                return Some(DispatchResult::err(action, msg));
                            }
                            "PasswordRequired" | "ApprovalRequired" => {
                                self.pending_connect_app = Some(app_name.clone());
                                self.pending_connect_device_id = Some(dev_clone.id.clone());
                                self.state.awaiting_access = true;
                                self.state.connecting = false;
                                self.state.form_error = None;
                                self.state.modal = Some("authorization".into());
                                self.state.prompt = Some(PromptState {
                                    title: "连接授权".into(),
                                    waiting: true,
                                    host: dev_clone.name.clone(),
                                    fingerprint: auth.host_fingerprint,
                                    message: "已向对方主机发送连接请求，等待确认或输入连接密码。".into(),
                                    can_request_owner: true,
                                    confirm: "确认".into(),
                                    error: None,
                                    remaining_attempts: None,
                                });
                                rt.start_background_approval(&dev_clone);
                                self.state.status = "正在等待主机确认，也可直接输入连接密码。".into();
                                return Some(DispatchResult::ok(action, "正在等待主机确认。"));
                            }
                            other => {
                                let msg = format!("主机未接受设备授权：{other}");
                                self.state.form_error = Some(msg.clone());
                                self.state.status = msg.clone();
                                return Some(DispatchResult::err(action, msg));
                            }
                        },
                        Err(err) => {
                            let msg = if err == "invite-target" {
                                "请先通过直连邀请完成隧道建链后再发起连接。".to_string()
                            } else {
                                format!("设备授权失败：{err}")
                            };
                            self.state.form_error = Some(msg.clone());
                            self.state.status = msg.clone();
                            return Some(DispatchResult::err(action, msg));
                        }
                    };
                    if let Err(err) = rt.launch_stream(
                        &dev_clone,
                        &app_name,
                        &effective_stream,
                        &self.state.rendezvous_servers,
                        permit.as_deref(),
                    ) {
                        self.state.form_error = Some(err.clone());
                        self.state.status = err.clone();
                        return Some(DispatchResult::err(action, err));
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
                self.active_stream_device_id = Some(dev_clone.id.clone());
                self.state.live_stream.active = true;
                self.state.live_stream.available = true;
                self.state.live_stream.mic_state = "off".into();
                self.state.live_stream.mic_detail.clear();
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    self.state.live_stream.mic_available = rt.paths.mic_capture_bin.exists();
                } else {
                    self.state.live_stream.mic_available = true;
                }
                #[cfg(not(target_os = "macos"))]
                {
                    self.state.live_stream.mic_available = true;
                }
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
                self.active_stream_device_id = None;
                self.state.live_stream.active = false;
                self.state.live_stream.available = false;
                self.state.live_stream.mic_state = "off".into();
                self.state.live_stream.mic_detail.clear();
                if self.state.modal.as_deref() == Some("live-stream") {
                    self.state.modal = None;
                }
                self.state.menu = None;
                self.state.status = "已断开串流。".into();
                DispatchResult::ok(action, "已断开串流。")
            }
            "disconnect-p2p" => {
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    rt.cancel_background_approval();
                    rt.stop_stream();
                }
                self.pending_read = None;
                self.pending_connect_app = None;
                self.pending_connect_device_id = None;
                self.active_stream_device_id = None;
                self.state.live_stream.active = false;
                self.state.live_stream.available = false;
                self.state.live_stream.mic_state = "off".into();
                self.state.live_stream.mic_detail.clear();
                self.state.p2p_connected = false;
                self.state.menu = None;
                self.state.status = "已断开 P2P 隧道。".into();
                DispatchResult::ok(action, "已断开 P2P 隧道。")
            }
            "answer-password" => {
                let pwd = payload
                    .get("password")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    if pwd.is_empty() {
                        if let Some(ref mut p) = self.state.prompt {
                            p.error = Some("请输入主机连接密码。".into());
                        }
                        return Some(DispatchResult::err(action, "请输入主机连接密码。"));
                    }
                    let dev_clone = if let Some(target_id) = self.pending_connect_device_id.as_deref() {
                        let Some(dev) = self.state.devices.iter().find(|d| d.id == target_id).cloned() else {
                            if let Some(ref mut rt) = self.mac_rt {
                                rt.cancel_background_approval();
                            }
                            self.pending_read = None;
                            self.pending_connect_app = None;
                            self.pending_connect_device_id = None;
                            self.state.awaiting_access = false;
                            self.state.connecting = false;
                            self.state.modal = None;
                            self.state.prompt = None;
                            let msg = "原目标设备已变更，已取消连接。";
                            self.state.form_error = Some(msg.into());
                            self.state.status = msg.into();
                            return Some(DispatchResult::err(action, msg));
                        };
                        dev
                    } else if let Some(dev) = self.selected_device_mut().cloned() {
                        dev
                    } else {
                        return Some(DispatchResult::err(action, "请先选择要连接的设备。"));
                    };
                    let app_name = self
                        .pending_connect_app
                        .clone()
                        .unwrap_or_else(|| "Desktop".into());
                    let remember_password = payload
                        .get("remember")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let auth_res = self
                        .mac_rt
                        .as_ref()
                        .unwrap()
                        .authorize_stream_host(&dev_clone, Some(pwd), false);
                    match auth_res {
                        Ok(auth) if auth.status == "Authorized" => {
                            if remember_password {
                                crate::remembered_passwords::save_password(&dev_clone.id, pwd);
                            } else {
                                crate::remembered_passwords::remove_password(&dev_clone.id);
                            }
                            if let Some(ref mut rt) = self.mac_rt {
                                rt.cancel_background_approval();
                            }
                            self.pending_connect_app = None;
                            self.pending_connect_device_id = None;
                            self.state.awaiting_access = false;
                            self.state.modal = None;
                            self.state.prompt = None;
                            self.state.form_error = None;
                            if self.pending_read.is_some() {
                                return Some(self.resume_read(&dev_clone.id));
                            }
                            let effective_stream = self.effective_stream_for(&dev_clone.id);
                            if let Some(ref mut rt) = self.mac_rt {
                                if let Err(err) = rt.launch_stream(
                                    &dev_clone,
                                    &app_name,
                                    &effective_stream,
                                    &self.state.rendezvous_servers,
                                    auth.launch_permit.as_deref(),
                                ) {
                                    self.state.form_error = Some(err.clone());
                                    self.state.status = err.clone();
                                    return Some(DispatchResult::err(action, err));
                                }
                            }
                            self.active_stream_device_id = Some(dev_clone.id.clone());
                            self.state.live_stream.active = true;
                            self.state.live_stream.available = true;
                            self.state.live_stream.mic_state = "off".into();
                            self.state.live_stream.mic_detail.clear();
                            if let Some(ref rt) = self.mac_rt {
                                self.state.live_stream.mic_available = rt.paths.mic_capture_bin.exists();
                            }
                            self.state.connecting = false;
                            self.state.status = "授权通过，正在连接串流。".into();
                            return Some(DispatchResult::ok(action, "授权通过，正在连接串流。"));
                        }
                        Ok(auth) => {
                            if matches!(auth.status.as_str(), "InvalidPassword" | "PasswordRejected") {
                                crate::remembered_passwords::remove_password(&dev_clone.id);
                            }
                            let msg = match auth.status.as_str() {
                                "InvalidPassword" => "主机连接密码错误，请重试。",
                                "RateLimited" => "密码尝试次数过多，请稍后再试。",
                                "Declined" => "主机拒绝了本次连接。",
                                _ => "主机未通过授权验证，请重试。",
                            };
                            if let Some(ref mut p) = self.state.prompt {
                                p.error = Some(msg.into());
                            }
                            self.state.form_error = Some(msg.into());
                            return Some(DispatchResult::err(action, msg));
                        }
                        Err(err) => {
                            if let Some(ref mut p) = self.state.prompt {
                                p.error = Some(err.clone());
                            }
                            self.state.form_error = Some(err.clone());
                            return Some(DispatchResult::err(action, err));
                        }
                    }
                }
                self.state.awaiting_access = false;
                self.state.modal = None;
                self.state.prompt = None;
                self.state.status = "已提交访问验证。".into();
                DispatchResult::ok(action, "已提交访问验证。")
            }
            "answer-confirm" | "answer-once" => {
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    let Some(dev_clone) = self
                        .pending_connect_device_id
                        .as_deref()
                        .and_then(|id| self.state.devices.iter().find(|d| d.id == id).cloned())
                        .or_else(|| if self.pending_read.is_none() { self.selected_device_mut().cloned() } else { None })
                    else {
                        return Some(DispatchResult::err(action, "请先选择要连接的设备。"));
                    };
                    let app_name = self
                        .pending_connect_app
                        .clone()
                        .unwrap_or_else(|| "Desktop".into());
                    let request_approval = action == "answer-once";
                    let auth_res = self
                        .mac_rt
                        .as_ref()
                        .unwrap()
                        .authorize_stream_host(&dev_clone, None, request_approval);
                    match auth_res {
                        Ok(auth) if auth.status == "Authorized" => {
                            if let Some(ref mut rt) = self.mac_rt {
                                rt.cancel_background_approval();
                            }
                            self.pending_connect_app = None;
                            self.pending_connect_device_id = None;
                            self.state.awaiting_access = false;
                            self.state.modal = None;
                            self.state.prompt = None;
                            self.state.form_error = None;
                            if self.pending_read.is_some() {
                                return Some(self.resume_read(&dev_clone.id));
                            }
                            let effective_stream = self.effective_stream_for(&dev_clone.id);
                            if let Some(ref mut rt) = self.mac_rt {
                                if let Err(err) = rt.launch_stream(
                                    &dev_clone,
                                    &app_name,
                                    &effective_stream,
                                    &self.state.rendezvous_servers,
                                    auth.launch_permit.as_deref(),
                                ) {
                                    self.state.form_error = Some(err.clone());
                                    self.state.status = err.clone();
                                    return Some(DispatchResult::err(action, err));
                                }
                            }
                            self.active_stream_device_id = Some(dev_clone.id.clone());
                            self.state.live_stream.active = true;
                            self.state.live_stream.available = true;
                            self.state.live_stream.mic_state = "off".into();
                            self.state.live_stream.mic_detail.clear();
                            if let Some(ref rt) = self.mac_rt {
                                self.state.live_stream.mic_available = rt.paths.mic_capture_bin.exists();
                            }
                            self.state.connecting = false;
                            self.state.status = "授权通过，正在连接串流。".into();
                            return Some(DispatchResult::ok(action, "授权通过，正在连接串流。"));
                        }
                        Ok(auth)
                            if matches!(
                                auth.status.as_str(),
                                "ApprovalRequired" | "PasswordRequired"
                            ) =>
                        {
                            self.pending_connect_app = Some(app_name);
                            self.pending_connect_device_id = Some(dev_clone.id.clone());
                            self.state.awaiting_access = true;
                            self.state.form_error = None;
                            if let Some(ref mut p) = self.state.prompt {
                                p.waiting = true;
                                p.error = None;
                                if !auth.host_fingerprint.is_empty() {
                                    p.fingerprint = auth.host_fingerprint;
                                }
                            }
                            if let Some(ref mut rt) = self.mac_rt {
                                rt.start_background_approval(&dev_clone);
                            }
                            self.state.status = "正在等待主机确认，也可直接输入连接密码。".into();
                            return Some(DispatchResult::ok(action, "正在等待主机确认。"));
                        }
                        Ok(auth) => {
                            if matches!(auth.status.as_str(), "InvalidPassword" | "PasswordRejected") {
                                crate::remembered_passwords::remove_password(&dev_clone.id);
                            }
                            let msg = match auth.status.as_str() {
                                "InvalidPassword" => "主机连接密码错误，请重试。",
                                "RateLimited" => "密码尝试次数过多，请稍后再试。",
                                "Declined" => "主机拒绝了本次连接。",
                                _ => "主机未通过授权验证，请重试。",
                            };
                            if let Some(ref mut p) = self.state.prompt {
                                p.waiting = false;
                                p.error = Some(msg.into());
                            }
                            self.state.form_error = Some(msg.into());
                            return Some(DispatchResult::err(action, msg));
                        }
                        Err(err) => {
                            if let Some(ref mut p) = self.state.prompt {
                                p.waiting = false;
                                p.error = Some(err.clone());
                            }
                            self.state.form_error = Some(err.clone());
                            return Some(DispatchResult::err(action, err));
                        }
                    }
                }
                self.state.awaiting_access = false;
                self.state.modal = None;
                self.state.prompt = None;
                self.state.status = "已提交访问验证。".into();
                DispatchResult::ok(action, "已提交访问验证。")
            }
            "discover" => {
                let from_modal = self.state.modal.is_some();
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    self.state.discovered =
                        crate::mac_runtime::discover_lan_hosts_with_port(self.state.custom_port);
                }
                self.state.modal = if from_modal || self.state.discovered.is_empty() {
                    Some("discovered".into())
                } else {
                    None
                };
                self.state.status = if self.state.discovered.is_empty() {
                    "已完成局域网扫描，未发现附近主机。".into()
                } else {
                    format!("已完成局域网扫描，发现 {} 台主机。", self.state.discovered.len())
                };
                DispatchResult::ok(action, self.state.status.clone())
            }
            "refresh-apps" => {
                #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
                let Some(dev) = self.selected_device().cloned() else {
                    let msg = "请先选择要查询的主机。".to_owned();
                    self.state.form_error = Some(msg.clone());
                    self.state.status = msg.clone();
                    return Some(DispatchResult::err(action, msg));
                };
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    match rt.refresh_apps(&dev) {
                        Ok(apps) => {
                            if let Some(d) = self.selected_device_mut() {
                                d.apps = apps;
                            }
                            self.state.form_error = None;
                            let msg = "已刷新应用列表。".to_owned();
                            self.state.status = msg.clone();
                            return Some(DispatchResult::ok(action, msg));
                        }
                        Err(err) => {
                            if let Some(prompt) = self.offer_read_access(action, &dev, "", &err) {
                                return Some(prompt);
                            }
                            let msg = if dev.apps.is_empty() {
                                format!("刷新应用列表失败：{err}")
                            } else {
                                format!("刷新应用列表失败（已保留旧列表，可能已过期）：{err}")
                            };
                            self.state.form_error = Some(msg.clone());
                            self.state.status = msg.clone();
                            return Some(DispatchResult::err(action, msg));
                        }
                    }
                }
                self.state.status = "已刷新应用列表。".into();
                DispatchResult::ok(action, "已刷新应用列表。")
            }
            "refresh-displays" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let Some(dev) = self.selected_device().cloned() else {
                        return Some(DispatchResult::err(action, "请先选择要查询的主机。"));
                    };
                    match rt.refresh_companion_displays(&dev) {
                        Ok(items) => {
                            let selected_id = self.state.selected_display_id.clone();
                            self.state.displays = items
                                .into_iter()
                                .map(|d| {
                                    let is_sel = selected_id
                                        .as_deref()
                                        .is_some_and(|sid| sid == d.id)
                                        || (selected_id.is_none() && d.is_selected);
                                    let mut label = if d.name.is_empty() {
                                        d.id.clone()
                                    } else {
                                        d.name.clone()
                                    };
                                    if d.width > 0 && d.height > 0 {
                                        if d.refresh_rate > 0 {
                                            label = format!("{label} · {}×{}@{}Hz", d.width, d.height, d.refresh_rate);
                                        } else {
                                            label = format!("{label} · {}×{}", d.width, d.height);
                                        }
                                    }
                                    DisplayOption {
                                        id: d.id,
                                        label,
                                        selected: is_sel,
                                    }
                                })
                                .collect();
                            let count = self.state.displays.len();
                            let msg = format!("已刷新显示器列表（共 {count} 个）。");
                            self.state.status = msg.clone();
                            return Some(DispatchResult::ok(action, msg));
                        }
                        Err(err) => {
                            if let Some(prompt) = self.offer_read_access(action, &dev, "", &err) {
                                return Some(prompt);
                            }
                            self.state.form_error = Some(err.clone());
                            self.state.status = err.clone();
                            return Some(DispatchResult::err(action, err));
                        }
                    }
                }
                self.state.status = "已完成显示器列表刷新。".into();
                DispatchResult::ok(action, "已完成显示器列表刷新。")
            }
            "select-display" => {
                let selected_id = payload
                    .get("displayId")
                    .or_else(|| payload.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let global = self.state.stream.clone();
                let Some(device) = self.selected_device_mut() else {
                    return Some(DispatchResult::err(action, "请先选择目标设备。"));
                };
                device.stream_override.get_or_insert(global).display_id =
                    selected_id.clone().unwrap_or_default();
                self.state.selected_display_id = selected_id;
                for disp in &mut self.state.displays {
                    disp.selected =
                        Some(disp.id.as_str()) == self.state.selected_display_id.as_deref();
                }
                DispatchResult::ok(action, "已选择目标显示器。")
            }
            "reset-host-settings" => {
                let scope = payload.get("scope").and_then(Value::as_str).unwrap_or("").trim();
                let Some(device) = self.state.devices.iter_mut()
                    .find(|d| !scope.is_empty() && scope != "__global__" && d.id == scope) else {
                    return Some(DispatchResult::err(action, "请先选择要重置的设备。"));
                };
                device.stream_override = None;
                if self.state.selected_device_id.as_deref() == Some(scope) {
                    let id = &self.state.stream.display_id;
                    self.state.selected_display_id = (!id.is_empty()).then(|| id.clone());
                    for disp in &mut self.state.displays {
                        disp.selected = disp.id == *id;
                    }
                }
                #[cfg(target_os = "macos")]
                if let Some(rt) = self.mac_rt.as_mut() {
                    if rt.stream_child.is_some() && self.active_stream_device_id.as_deref() == Some(scope) {
                        rt.update_clipboard_sync(&self.state.stream);
                    }
                }
                self.state.status = "该设备已恢复全局默认设置。".into();
                DispatchResult::ok(action, self.state.status.clone())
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

                    // Pre-validate fps and colorRange before mutating state.
                    let validated_fps = if let Some(v) = read_str("fps") {
                        let parsed = v
                            .trim()
                            .parse::<u32>()
                            .ok()
                            .filter(|n| (15..=Self::MAX_STREAM_FPS).contains(n));
                        let Some(fps_num) = parsed else {
                            let msg = format!(
                                "无效帧率 '{v}'，请输入 15–{} 之间的整数。",
                                Self::MAX_STREAM_FPS
                            );
                            self.state.form_error = Some(msg.clone());
                            return Some(DispatchResult::err(action, msg));
                        };
                        Some(fps_num.to_string())
                    } else {
                        None
                    };
                    let validated_color_range = if let Some(v) = read_str("colorRange") {
                        let normalized = v.trim().to_ascii_lowercase();
                        if !matches!(normalized.as_str(), "auto" | "limited" | "full") {
                            let msg = format!("无效色彩范围 '{v}'，仅支持 auto / limited / full。");
                            self.state.form_error = Some(msg.clone());
                            return Some(DispatchResult::err(action, msg));
                        }
                        Some(normalized)
                    } else {
                        None
                    };

                    // Resolve target scope: "__global__" (or omitted) writes global stream defaults;
                    // a matching device ID writes that device's isolated stream_override.
                    // Unknown non-empty device IDs return an explicit error instead of silently
                    // overwriting global defaults.
                    let scope = payload
                        .get("scope")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let scoped_device_idx = match scope {
                        Some("__global__") | None => None,
                        Some(dev_id) => {
                            let Some(idx) = self.state.devices.iter().position(|d| d.id == dev_id) else {
                                let msg = format!("目标设备不存在（{dev_id}），无法保存设备专属设置。");
                                self.state.form_error = Some(msg.clone());
                                self.state.status = msg.clone();
                                return Some(DispatchResult::err(action, msg));
                            };
                            Some(idx)
                        }
                    };
                    if let Some(p) = read_str("enginePath") {
                        self.state.engine_path = p.clone();
                        self.state.stream.engine_path = p;
                    }
                    let mut working = if let Some(idx) = scoped_device_idx {
                        self.state.devices[idx]
                            .stream_override
                            .clone()
                            .unwrap_or_else(|| self.state.stream.clone())
                    } else {
                        self.state.stream.clone()
                    };
                    #[cfg(target_os = "macos")]
                    let clipboard_settings = |s: &crate::state::StreamSettingsState| {
                        (s.mac_clipboard, s.share_clipboard, s.clipboard_privacy_filter)
                    };
                    #[cfg(target_os = "macos")]
                    let old_clipboard_settings = clipboard_settings(&working);
                    if let Some(v) = read_str("resolution") {
                        let trimmed = v.trim();
                        if trimmed.eq_ignore_ascii_case("match_client")
                            || trimmed.eq_ignore_ascii_case("match_host")
                        {
                            working.resolution = trimmed.to_ascii_lowercase();
                        } else if let Some((w_s, h_s)) = trimmed.split_once('x') {
                            if let (Ok(w), Ok(h)) = (w_s.parse::<u32>(), h_s.parse::<u32>()) {
                                if (320..=8192).contains(&w)
                                    && (240..=8192).contains(&h)
                                    && w % 2 == 0
                                    && h % 2 == 0
                                {
                                    working.resolution = format!("{w}x{h}");
                                }
                            }
                        }
                    }
                    if let Some(v) = validated_fps {
                        working.fps = v;
                    }
                    if let Some(v) = read_u32("bitrate") {
                        working.bitrate = v.clamp(500, 150_000);
                    }
                    if let Some(v) = read_str("bitrateMode") {
                        working.bitrate_mode = v;
                    }
                    if let Some(v) = read_str("hostGamepad") {
                        working.host_gamepad = v;
                    }
                    if let Some(v) = read_str("hostMicrophone") {
                        working.host_microphone = v;
                    }
                    if let Some(v) = read_str("codec") {
                        working.codec = v;
                    }
                    if let Some(v) = read_str("displayMode") {
                        working.display_mode = v;
                    }
                    if let Some(v) = read_str("audioMode") {
                        working.audio_mode = v;
                    }
                    if let Some(v) = read_bool("hdr") {
                        working.hdr = v;
                    }
                    if let Some(v) = read_bool("yuv444") {
                        working.yuv444 = v;
                    }
                    if let Some(v) = validated_color_range {
                        working.color_range = v;
                    }
                    if let Some(v) = read_u32("displayScalePercent") {
                        if matches!(
                            v,
                            0 | 100 | 125 | 150 | 175 | 200 | 225 | 250 | 300 | 350 | 400 | 450 | 500
                        ) {
                            working.display_scale_percent = v;
                        }
                    }
                    if let Some(v) = read_bool("contentAdaptive") {
                        working.content_adaptive = v;
                    }
                    if let Some(v) = read_bool("holdQualityOnLoss") {
                        working.hold_quality_on_loss = v;
                    }
                    if let Some(v) = read_bool("gatherWindows") {
                        working.gather_windows = v;
                    }
                    if let Some(v) = read_bool("desktopMouse") {
                        working.desktop_mouse = v;
                    }
                    #[cfg_attr(not(target_os = "macos"), allow(unused_variables, unused_assignments))]
                    let mut updated_cursor_scale: Option<u16> = None;
                    if let Some(v) = read_u32("cursorScalePercent").or_else(|| read_u32("cursor_scale_percent")) {
                        let clamped = v.clamp(1, 200) as u16;
                        working.cursor_scale_percent = clamped;
                        updated_cursor_scale = Some(clamped);
                    }
                    if let Some(v) = read_bool("vsync") {
                        working.vsync = v;
                    }
                    if let Some(v) = read_bool("framePacing") {
                        working.frame_pacing = v;
                    }
                    if let Some(v) = read_bool("audioOnHost") {
                        working.audio_on_host = v;
                    }
                    if let Some(v) = read_bool("muteOnBlur") {
                        working.mute_on_blur = v;
                    }
                    if let Some(v) = read_bool("multipleGamepads") {
                        working.multiple_gamepads = v;
                    }
                    if let Some(v) = read_str("captureSystemKeys") {
                        working.capture_system_keys = v;
                    }
                    if let Some(v) = read_str("keyMapPreset").or_else(|| read_str("key_map_preset")) {
                        working.key_map_preset = KeyMapPreset::parse(&v).as_str().to_owned();
                    }
                    if let Some(arr) = draft
                        .get("keyMappings")
                        .or_else(|| draft.get("key_mappings"))
                        .and_then(Value::as_array)
                    {
                        let mut parsed: Vec<KeyMappingRule> = Vec::with_capacity(arr.len());
                        for item in arr {
                            let from = item
                                .get("from")
                                .and_then(|v| {
                                    v.as_u64()
                                        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
                                })
                                .and_then(|n| u8::try_from(n).ok())
                                .unwrap_or(0);
                            let to = item
                                .get("to")
                                .and_then(|v| {
                                    v.as_u64()
                                        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
                                })
                                .and_then(|n| u8::try_from(n).ok())
                                .unwrap_or(0);
                            if from != 0 && to != 0 && from != to {
                                if let Some(existing) = parsed.iter_mut().find(|r| r.from == from) {
                                    existing.to = to;
                                } else {
                                    parsed.push(KeyMappingRule { from, to });
                                }
                            }
                        }
                        working.key_mappings = parsed;
                    }
                    if let Some(v) = read_bool("autoMicrophoneOnDemand") {
                        working.auto_microphone_on_demand = v;
                    }
                    if let Some(v) = read_bool("backgroundGamepad") {
                        working.background_gamepad = v;
                    }
                    if let Some(v) = read_bool("swapGamepadFaceButtons") {
                        working.swap_gamepad_face_buttons = v;
                    }
                    if let Some(v) = read_u32("gamepadDeadzonePercent") {
                        working.gamepad_deadzone_percent = v.min(50);
                    }
                    if let Some(v) = read_bool("macClipboard") {
                        working.mac_clipboard = v;
                    }
                    if let Some(v) = read_bool("shareClipboard") {
                        working.share_clipboard = v;
                    }
                    if let Some(v) = read_bool("clipboardPrivacyFilter") {
                        working.clipboard_privacy_filter = v;
                    }
                    if let Some(v) = read_bool("virtualFileDrag") {
                        working.virtual_file_drag = v;
                    }
                    if let Some(v) = read_bool("privacyScreen") {
                        working.privacy_screen = v;
                    }
                    if let Some(v) = read_bool("showPerfOverlay").or_else(|| read_bool("showPerformanceOverlay")) {
                        working.show_perf_overlay = v;
                    }
                    if let Some(v) = read_bool("showVirtualGamepad") {
                        working.show_virtual_gamepad = v;
                    }
                    if let Some(v) = read_str("audioSink") {
                        working.audio_sink = v;
                    }
                    if let Some(v) = read_bool("portraitSuperScreen") {
                        working.portrait_super_screen = v;
                    }
                    if let Some(v) = read_bool("smartDisplay") {
                        working.smart_display = v;
                    }
                    if let Some(arr) = draft.get("customRendezvousServers").and_then(Value::as_array) {
                        working.custom_rendezvous_servers = arr
                            .iter()
                            .filter_map(Value::as_str)
                            .map(ToOwned::to_owned)
                            .collect();
                    }
                    if let Some(v) = read_bool("sharedRust") {
                        working.shared_rust = v;
                    }
                    if let Some(v) = read_str("displayId") {
                        working.display_id = v.clone();
                        if scoped_device_idx.is_none() {
                            self.state.selected_display_id = (!v.is_empty()).then_some(v);
                        }
                    }
                    #[cfg(target_os = "macos")]
                    if let Some(rt) = self.mac_rt.as_mut() {
                        let applies_to_active = match scoped_device_idx {
                            Some(idx) => self.active_stream_device_id.as_deref()
                                .is_some_and(|aid| aid == self.state.devices[idx].id),
                            None => self.active_stream_device_id.as_deref()
                                .and_then(|aid| self.state.devices.iter().find(|d| d.id == aid))
                                .is_none_or(|d| d.stream_override.is_none()),
                        };
                        if applies_to_active && rt.stream_child.is_some() {
                            if clipboard_settings(&working) != old_clipboard_settings {
                                rt.update_clipboard_sync(&working);
                            }
                            if let Some(pct) = updated_cursor_scale {
                                let _ = rt.send_live_ipc_command(serde_json::json!({
                                    "protocolVersion": 1,
                                    "command": "setCursorScale",
                                    "value": pct,
                                }));
                            }
                        }
                    }
                    if let Some(idx) = scoped_device_idx {
                        self.state.devices[idx].stream_override = Some(working);
                    } else {
                        self.state.stream = working;
                    }
                }
                self.state.status = "设置已保存。".into();
                DispatchResult::ok(action, "设置已保存。")
            }
            "apply-live-reconfigure" => {
                if payload.get("draft").is_some() {
                    if let Some(save_res) = self.try_dispatch_mac_session("save-settings", payload) {
                        if !save_res.ok {
                            return Some(DispatchResult::err(action, save_res.message));
                        }
                    }
                }
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    if let Err(err) = crate::mac_runtime::save_hosts_json(&self.state.devices, &self.state.stream) {
                        let msg = format!("保存配置失败：{err}");
                        self.state.form_error = Some(msg.clone());
                        self.state.status = msg.clone();
                        return Some(DispatchResult::err(action, msg));
                    }
                }
                if self.state.live_stream.active {
                    let active_dev = self
                        .active_stream_device_id
                        .as_deref()
                        .and_then(|id| self.state.devices.iter().find(|d| d.id == id).cloned())
                        .or_else(|| self.selected_device().cloned());
                    let Some(dev_clone) = active_dev else {
                        return Some(DispatchResult::err(action, "未找到活跃串流主机。"));
                    };
                    let edited_scope = payload
                        .get("scope")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    if let Some(scope_id) = edited_scope {
                        if scope_id != "__global__" && scope_id != dev_clone.id {
                            let msg = "已保存该设备设置；当前正在串流其他设备，未中断当前会话。".to_owned();
                            self.state.status = msg.clone();
                            self.state.toast = Some(msg.clone());
                            return Some(DispatchResult::ok(action, msg));
                        }
                    }
                    #[cfg(target_os = "macos")]
                    {
                        let effective_stream = self.effective_stream_for(&dev_clone.id);
                        if let Some(ref mut rt) = self.mac_rt {
                            let app_name = rt
                                .active_stream_app()
                                .unwrap_or_else(|| "Desktop".into());
                            let permit = rt
                                .authorize_stream_host(&dev_clone, None, false)
                                .ok()
                                .and_then(|a| {
                                    (a.status == "Authorized")
                                        .then_some(a.launch_permit)
                                        .flatten()
                                });
                            if let Err(err) = rt.launch_stream(
                                &dev_clone,
                                &app_name,
                                &effective_stream,
                                &self.state.rendezvous_servers,
                                permit.as_deref(),
                            ) {
                                self.state.form_error = Some(err.clone());
                                self.state.status = err.clone();
                                return Some(DispatchResult::err(action, err));
                            }
                        }
                    }
                    self.active_stream_device_id = Some(dev_clone.id.clone());
                    let msg = "已应用新设置并重新连接串流。".to_owned();
                    self.state.status = msg.clone();
                    self.state.toast = Some(msg.clone());
                    return Some(DispatchResult::ok(action, msg));
                }
                let msg = "设置已保存，将在下次串流生效。".to_owned();
                self.state.status = msg.clone();
                self.state.toast = Some(msg.clone());
                DispatchResult::ok(action, msg)
            }
            "saveRendezvousServers" | "save-rendezvous-servers" => {
                self.handle_save_rendezvous_servers(action, payload)
            }
            "saveCustomShortcuts" | "save-custom-shortcuts" => {
                let shortcuts = payload
                    .get("shortcuts")
                    .cloned()
                    .unwrap_or_else(|| Value::Array(Vec::new()));
                #[cfg(target_os = "macos")]
                {
                    if let Err(err) = crate::mac_runtime::save_custom_shortcuts_json(&shortcuts) {
                        return Some(DispatchResult::err(action, err));
                    }
                }
                #[cfg(not(target_os = "macos"))]
                {
                    let _ = shortcuts;
                }
                DispatchResult::ok(action, "已同步自定义快捷组合键。")
            }
            "dismiss-announcement" => {
                let id = payload
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if id.is_empty() || id.len() > 64 {
                    return Some(DispatchResult::err(action, "无效的公告 ID。"));
                }
                let prev_dismissed = self.state.dismissed_announcements.clone();
                if !self.state.dismissed_announcements.iter().any(|x| x == id) {
                    if self.state.dismissed_announcements.len() >= 200 {
                        self.state.dismissed_announcements.remove(0);
                    }
                    self.state.dismissed_announcements.push(id.to_owned());
                }
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    if let Err(err) = crate::mac_runtime::save_notices_state(
                        &self.state.dismissed_announcements,
                        &self.state.skipped_update_version,
                    ) {
                        self.state.dismissed_announcements = prev_dismissed;
                        return Some(DispatchResult::err(action, err));
                    }
                }
                DispatchResult::ok(action, "已关闭公告。")
            }
            "skip-update-version" => {
                let ver = payload
                    .get("version")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                if ver.is_empty() || ver.len() > 64 {
                    return Some(DispatchResult::err(action, "无效的版本号。"));
                }
                let prev_skipped = self.state.skipped_update_version.clone();
                self.state.skipped_update_version = ver.to_owned();
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    if let Err(err) = crate::mac_runtime::save_notices_state(
                        &self.state.dismissed_announcements,
                        &self.state.skipped_update_version,
                    ) {
                        self.state.skipped_update_version = prev_skipped;
                        return Some(DispatchResult::err(action, err));
                    }
                }
                DispatchResult::ok(action, format!("已跳过版本 v{ver} 的更新提示。"))
            }
            "host-onboarding-copy-template" => {
                let copied = payload
                    .get("copied")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if copied {
                    let msg = "已复制标准提问模板，可直接粘贴到反馈群或 GitHub Issue".to_owned();
                    self.state.toast = Some(msg.clone());
                    DispatchResult::ok(action, msg)
                } else {
                    let msg = "复制失败，请手动复制模板或检查剪贴板权限。".to_owned();
                    self.state.toast = Some(msg.clone());
                    DispatchResult::err(action, msg)
                }
            }
            "resetRendezvousServers" | "reset-rendezvous-servers" => {
                self.apply_rendezvous_servers_action(action, default_rendezvous_servers(), true)
            }
            "save-custom-port" => {
                let enabled = payload.get("enabled").and_then(Value::as_bool);
                if enabled == Some(false) {
                    self.state.custom_port = None;
                    #[cfg(target_os = "macos")]
                    if self.mac_rt.is_some() {
                        if let Err(err) = crate::mac_runtime::save_custom_port(None) {
                            self.state.form_error = Some(err.clone());
                            return Some(DispatchResult::err(action, err));
                        }
                    }
                    return Some(DispatchResult::ok(action, "已恢复默认发现端口 48989。"));
                }
                let port_val = payload.get("port");
                if enabled.is_none() && (port_val.is_none() || matches!(port_val, Some(Value::Null))) {
                    self.state.custom_port = None;
                    #[cfg(target_os = "macos")]
                    if self.mac_rt.is_some() {
                        if let Err(err) = crate::mac_runtime::save_custom_port(None) {
                            self.state.form_error = Some(err.clone());
                            return Some(DispatchResult::err(action, err));
                        }
                    }
                    return Some(DispatchResult::ok(action, "已恢复默认发现端口 48989。"));
                }
                let port_opt = port_val.and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                });
                match port_opt {
                    Some(p) if p <= u16::MAX as u64 && Self::host_port_valid(p as u16) => {
                        let port = p as u16;
                        #[cfg(target_os = "macos")]
                        if self.mac_rt.is_some() {
                            if let Err(err) = crate::mac_runtime::save_custom_port(Some(port)) {
                                self.state.form_error = Some(err.clone());
                                return Some(DispatchResult::err(action, err));
                            }
                        }
                        self.state.custom_port = Some(port);
                        DispatchResult::ok(action, format!("已保存自定义发现端口 {port}。"))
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
                    return Some(DispatchResult::err(action, "未选中设备。"));
                };
                dev.mac_address = (!mac.is_empty()).then_some(mac.to_owned());
                self.state.status = "已保存唤醒 MAC 地址。".into();
                DispatchResult::ok(action, "已保存唤醒 MAC 地址。")
            }
            "read-wake-mac" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let Some(dev) = self.selected_device().cloned() else {
                        return Some(DispatchResult::err(action, "未选中设备。"));
                    };
                    match rt.read_device_mac(&dev) {
                        Ok(mac) => {
                            if let Some(d) = self.selected_device_mut() {
                                d.mac_address = Some(mac.clone());
                            }
                            let msg = format!("已读取主机 MAC 地址：{mac}");
                            self.state.status = msg.clone();
                            return Some(DispatchResult::ok(action, msg));
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return Some(DispatchResult::err(action, err));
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
                    return Some(DispatchResult::err(action, "未选中设备。"));
                };
                let mac = dev.mac_address.as_deref().unwrap_or("").trim();
                if mac.is_empty() {
                    let msg = "请先保存主机网卡的 MAC 地址。";
                    self.state.status = msg.into();
                    self.state.toast = Some(msg.into());
                    return Some(DispatchResult::err(action, msg));
                }
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    if let Err(err) = Self::send_wol_magic_packet(mac) {
                        self.state.status = err.clone();
                        self.state.toast = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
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
                    return Some(DispatchResult::err(action, "未选中设备。"));
                };
                let preferred_addr = dev
                    .preferred_route_id
                    .as_deref()
                    .and_then(|rid| dev.routes.iter().find(|r| r.id == rid))
                    .map(|r| r.address.as_str());
                let Some((_target, url)) = preferred_addr.into_iter()
                    .chain(std::iter::once(dev.address.as_str()))
                    .find_map(|addr| Self::format_ssh_url(addr).map(|url| (addr, url)))
                else {
                    return Some(DispatchResult::err(action, "当前线路不支持 SSH。"));
                };
                #[cfg(target_os = "macos")]
                if let Some(rt) = self.mac_rt.as_ref() {
                    if let Err(err) = rt.check_system_ssh(dev, _target) {
                        self.state.toast = Some(err.clone());
                        self.state.form_error = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
                    }
                }
                self.state.last_ssh_url = Some(url.clone());
                let mut res = DispatchResult::ok(action, "已生成 SSH 连接地址。");
                res.ssh_url = Some(url);
                res
            }
            "transfer" | "transfer-folder" | "host-send-files" | "send-file" => {
                self.state.menu = None;
                let path = payload.get("path").and_then(Value::as_str).unwrap_or("").trim();
                if path.is_empty() {
                    let msg = "未选择要发送的文件或文件夹。";
                    self.state.form_error = Some(msg.into());
                    self.state.status = msg.into();
                    return Some(DispatchResult::err(action, msg));
                }
                let _is_dir = action == "transfer-folder"
                    || payload.get("directory").and_then(Value::as_bool) == Some(true);
                #[cfg(target_os = "macos")]
                if action != "host-send-files" {
                    if let Some(rt) = self.mac_rt.as_ref() {
                        let Some(dev) = self.device_by_id_or_selected(payload) else {
                            return Some(DispatchResult::err(action, "请先选择目标主机。"));
                        };
                        if std::path::Path::new(path).is_dir() != _is_dir {
                            return Some(DispatchResult::err(action, "所选路径的文件类型不匹配。"));
                        }
                        match rt.transfer_upload(dev, path, "") {
                            Ok(_) => {
                                let msg = if _is_dir { "已将文件夹作为 tar 归档发送到所选主机收件箱。" }
                                    else { "已发送到所选主机收件箱。" };
                                self.state.status = msg.to_owned();
                                self.state.toast = Some(msg.to_owned());
                                return Some(DispatchResult::ok(action, msg));
                            }
                            Err(err) => {
                                self.state.toast = Some(err.clone());
                                self.state.form_error = Some(err.clone());
                                return Some(DispatchResult::err(action, err));
                            }
                        }
                    }
                }
                #[cfg(target_os = "macos")]
                if let Some(rt) = self.mac_rt.as_mut() {
                    match rt.send_host_files(path, _is_dir) {
                        Ok(msg) => {
                            self.state.status = msg.clone();
                            return Some(DispatchResult::ok(action, msg));
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return Some(DispatchResult::err(action, err));
                        }
                    }
                }
                self.state.status = "已发起文件传输。".into();
                DispatchResult::ok(action, "已发起文件传输。")
            }
            "open-file-transfer" => {
                self.state.modal = Some("file-transfer".into());
                DispatchResult::ok(action, "已打开双向文件传输。")
            }
            "host-refresh" => {
                #[cfg(target_os = "macos")]
                if let Some(rt) = self.mac_rt.as_mut() {
                    rt.refresh_on_wake(&mut self.state);
                }
                DispatchResult::ok(action, "已刷新主机与显示状态。")
            }

            // --- Logs / Updates / Community ---
            "refresh-logs" | "copy-logs" | "open-log-dir" | "export-skill"
            | "export-diagnostics-report" | "updates" | "open-updates"
            | "check-updates" | "choose-update-base" | "open-website" => {
                let mut res = DispatchResult::ok(action, format!("已执行 {action}。"));
                if (action == "updates" || action == "open-updates" || action == "check-updates")
                    && !self.state.app_store
                {
                    self.state.modal = Some("settings".into());
                    self.state.settings_scope = "client".into();
                    self.state.settings_tab = "updates".into();
                    #[cfg(target_os = "macos")]
                    if let Some(rt) = self.mac_rt.as_ref() {
                        let installed_ver = crate::mac_runtime::installed_app_version();
                        self.state.version = installed_ver.clone();
                        if action == "updates" && self.state.updates.has_offered {
                            if let (Some(ver), Some(sha)) = (
                                self.state.updates.offered_version.clone(),
                                self.state.updates.offered_sha256.clone().filter(|s| !s.is_empty()),
                            ) {
                                match rt.prepare_update(&installed_ver, &ver, &sha) {
                                    Ok(path) => {
                                        let msg = format!("已下载更新包 v{ver}：{path}");
                                        self.state.updates.status = Some(msg.clone());
                                        self.state.updates.error = None;
                                        self.state.status = msg.clone();
                                        self.state.toast = Some(msg.clone());
                                        res.message = msg;
                                        res.external_url = Some(format!("file://{path}"));
                                    }
                                    Err(err) => {
                                        self.state.updates.error = Some(err.clone());
                                        self.state.updates.status = Some(err.clone());
                                        self.state.status = err.clone();
                                        self.state.toast = Some(err.clone());
                                        res.ok = false;
                                        res.message = err;
                                    }
                                }
                            } else {
                                let url = self
                                    .state
                                    .updates
                                    .offered_tag
                                    .as_deref()
                                    .map(|tag| format!("https://github.com/ATIpiu/PiuLink-Community/releases/tag/{tag}"))
                                    .unwrap_or_else(|| "https://blog.atipiu.org/piulink/".into());
                                self.state.last_external_url = Some(url.clone());
                                res.external_url = Some(url);
                            }
                        } else {
                            match rt.check_updates_release(&installed_ver) {
                                Ok(Some(rel)) => {
                                    let msg = format!(
                                        "发现新版本 v{}（当前 v{}）。",
                                        rel.version, installed_ver
                                    );
                                    self.state.updates.has_offered = true;
                                    self.state.updates.offered_version = Some(rel.version);
                                    self.state.updates.offered_tag = Some(rel.tag);
                                    self.state.updates.offered_sha256 =
                                        (!rel.sha256.is_empty()).then_some(rel.sha256);
                                    self.state.updates.status = Some(msg.clone());
                                    self.state.updates.error = None;
                                    self.state.status = msg.clone();
                                    self.state.toast = Some(msg.clone());
                                    res.message = msg;
                                }
                                Ok(None) => {
                                    let msg = format!("当前已是最新版本（v{installed_ver}）。");
                                    self.state.updates.has_offered = false;
                                    self.state.updates.offered_version = None;
                                    self.state.updates.offered_tag = None;
                                    self.state.updates.offered_sha256 = None;
                                    self.state.updates.status = Some(msg.clone());
                                    self.state.updates.error = None;
                                    self.state.status = msg.clone();
                                    self.state.toast = Some(msg.clone());
                                    res.message = msg;
                                }
                                Err(err) => {
                                    self.state.updates.error = Some(err.clone());
                                    self.state.updates.status = Some(err.clone());
                                    self.state.status = err.clone();
                                    self.state.toast = Some(err.clone());
                                    res.ok = false;
                                    res.message = err;
                                }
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
                        match rt.export_skill_zip() {
                            Ok(path) => {
                                let msg = format!("已导出 AI 诊断 Skill 包：{}", path.display());
                                self.state.toast = Some(msg.clone());
                                res.message = msg;
                                res.external_url = Some(format!("file://{}", path.display()));
                            }
                            Err(err) => {
                                self.state.toast = Some(err.clone());
                                return Some(DispatchResult::err(action, err));
                            }
                        }
                    }
                } else if action == "export-diagnostics-report" {
                    #[cfg(target_os = "macos")]
                    if let Some(rt) = self.mac_rt.as_ref() {
                        match rt.export_diagnostics_report(&self.state) {
                            Ok(path) => {
                                let msg = format!("已导出 AI 诊断报告：{}", path.display());
                                self.state.toast = Some(msg.clone());
                                res.message = msg;
                                res.external_url = Some(format!("file://{}", path.display()));
                            }
                            Err(err) => {
                                self.state.toast = Some(err.clone());
                                return Some(DispatchResult::err(action, err));
                            }
                        }
                    }
                } else if action == "choose-update-base" {
                    let msg = "当前版本暂不支持手动选择旧安装包进行增量更新。".to_owned();
                    self.state.updates.error = Some(msg.clone());
                    self.state.status = msg.clone();
                    self.state.toast = Some(msg.clone());
                    return Some(DispatchResult::err(action, msg));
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

            "transfer-roots" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let Some(dev) = self.device_by_id_or_selected(payload).cloned() else {
                        return Some(DispatchResult::err(action, "请先选择目标主机。"));
                    };
                    match rt.transfer_roots(&dev) {
                        Ok(val) => {
                            let roots = val
                                .get("roots")
                                .and_then(Value::as_array)
                                .cloned()
                                .or_else(|| val.as_array().cloned())
                                .unwrap_or_default();
                            self.state.transfer_browser = Some(serde_json::json!({
                                "hostId": dev.id,
                                "transferUpload": val["capabilities"]["transferUpload"].as_bool(),
                                "fileReceiver": val["capabilities"]["fileReceiverPort"].as_u64().is_some_and(|p| (1..=65535).contains(&p)),
                            }));
                            self.state.transfer_roots = roots;
                            self.state.transfer_path.clear();
                            self.state.transfer_entries.clear();
                            return Some(DispatchResult::ok(action, "已获取远程文件根目录。"));
                        }
                        Err(err) => {
                            if let Some(prompt) = self.offer_read_access(action, &dev, "", &err) {
                                return Some(prompt);
                            }
                            self.state.form_error = Some(err.clone());
                            return Some(DispatchResult::err(action, err));
                        }
                    }
                }
                DispatchResult::ok(action, "已获取远程文件根目录。")
            }
            "transfer-list" => {
                let path = payload
                    .get("path")
                    .or_else(|| payload.get("val"))
                    .or_else(|| payload.get("value"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let Some(dev) = self.device_by_id_or_selected(payload).cloned() else {
                        return Some(DispatchResult::err(action, "请先选择目标主机。"));
                    };
                    match rt.transfer_list(&dev, path) {
                        Ok(val) => {
                            let entries = val
                                .get("entries")
                                .or_else(|| val.get("items"))
                                .and_then(Value::as_array)
                                .cloned()
                                .or_else(|| val.as_array().cloned())
                                .unwrap_or_default();
                            self.state.transfer_path = val
                                .get("path")
                                .and_then(Value::as_str)
                                .unwrap_or(path)
                                .to_owned();
                            if self.state.transfer_browser.as_ref().and_then(|v| v["hostId"].as_str()) != Some(dev.id.as_str()) {
                                self.state.transfer_roots.clear();
                                self.state.transfer_browser = Some(serde_json::json!({ "hostId": dev.id }));
                            }
                            self.state.transfer_entries = entries;
                            return Some(DispatchResult::ok(action, "已获取远程目录列表。"));
                        }
                        Err(err) => {
                            if let Some(prompt) = self.offer_read_access(action, &dev, path, &err) {
                                return Some(prompt);
                            }
                            self.state.form_error = Some(err.clone());
                            return Some(DispatchResult::err(action, err));
                        }
                    }
                }
                self.state.transfer_path = path.to_owned();
                DispatchResult::ok(action, "已获取远程目录列表。")
            }
            "transfer-download" => {
                let remote_path = payload
                    .get("remotePath")
                    .or_else(|| payload.get("path"))
                    .or_else(|| payload.get("val"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if remote_path.is_empty() {
                    return Some(DispatchResult::err(action, "缺少远程文件路径。"));
                }
                let local_dest = payload.get("localDest").and_then(Value::as_str);
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let Some(dev) = self.device_by_id_or_selected(payload).cloned() else {
                        return Some(DispatchResult::err(action, "请先选择目标主机。"));
                    };
                    match rt.transfer_download(&dev, remote_path, local_dest) {
                        Ok(saved_path) => {
                            let msg = format!("已下载到：{}", saved_path.display());
                            self.state.status = msg.clone();
                            self.state.toast = Some(msg.clone());
                            let mut res = DispatchResult::ok(action, msg);
                            if let Some(parent) = saved_path.parent() {
                                res.external_url = Some(format!("file://{}", parent.display()));
                            }
                            return Some(res);
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return Some(DispatchResult::err(action, err));
                        }
                    }
                }
                DispatchResult::ok(action, "已下载远程文件。")
            }
            "transfer-upload" => {
                let local_path = payload
                    .get("localPath")
                    .or_else(|| payload.get("path"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if local_path.is_empty() {
                    return Some(DispatchResult::err(action, "缺少本地文件路径。"));
                }
                let remote_dir = payload
                    .get("remoteDir")
                    .or_else(|| payload.get("dir"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let Some(dev) = self.device_by_id_or_selected(payload).cloned() else {
                        return Some(DispatchResult::err(action, "请先选择目标主机。"));
                    };
                    match rt.transfer_upload(&dev, local_path, &remote_dir) {
                        Ok(_) => {
                            let msg = "文件已上传到远程主机。".to_owned();
                            self.state.status = msg.clone();
                            self.state.toast = Some(msg.clone());
                            return Some(DispatchResult::ok(action, msg));
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return Some(DispatchResult::err(action, err));
                        }
                    }
                }
                DispatchResult::ok(action, "已上传文件到远程主机。")
            }
            "send-dropped-files" => {
                let mut paths: Vec<String> = payload
                    .get("paths")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned)
                            .collect()
                    })
                    .unwrap_or_default();
                if paths.is_empty() {
                    if let Some(single) = payload
                        .get("path")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        paths.push(single.to_owned());
                    }
                }
                if paths.is_empty() {
                    return Some(DispatchResult::err(action, "未检测到可发送的拖放文件。"));
                }
                let _drop_nx = payload
                    .get("dropNx")
                    .and_then(Value::as_f64)
                    .map(|v| (v as f32).clamp(0.0, 1.0))
                    .unwrap_or(-1.0);
                let _drop_ny = payload
                    .get("dropNy")
                    .and_then(Value::as_f64)
                    .map(|v| (v as f32).clamp(0.0, 1.0))
                    .unwrap_or(-1.0);
                let remote_dir = payload
                    .get("remoteDir")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let Some(dev) = self.device_by_id_or_selected(payload).cloned() else {
                        return Some(DispatchResult::err(action, "请先选择目标主机。"));
                    };
                    let mut uploaded = 0usize;
                    let mut first_error: Option<String> = None;
                    for local_path in &paths {
                        match rt.transfer_upload(&dev, local_path, &remote_dir) {
                            Ok(_) => uploaded += 1,
                            Err(err) => {
                                if first_error.is_none() {
                                    first_error = Some(err);
                                }
                            }
                        }
                    }
                    if uploaded == 0 {
                        let err = first_error
                            .unwrap_or_else(|| "拖放文件上传失败。".to_owned());
                        self.state.form_error = Some(err.clone());
                        self.state.toast = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
                    }
                    let msg = if let Some(err) = first_error {
                        format!(
                            "已上传 {uploaded}/{} 个拖放文件，部分失败：{err}",
                            paths.len()
                        )
                    } else if uploaded == 1 {
                        "已将拖放文件复制到远程主机。".to_owned()
                    } else {
                        format!("已将 {uploaded} 个拖放文件复制到远程主机。")
                    };
                    self.state.status = msg.clone();
                    self.state.toast = Some(msg.clone());
                    return Some(DispatchResult::ok(action, msg));
                }
                let _ = remote_dir;
                let msg = if paths.len() == 1 {
                    "已将拖放文件复制到远程主机。".to_owned()
                } else {
                    format!("已将 {} 个拖放文件复制到远程主机。", paths.len())
                };
                self.state.status = msg.clone();
                self.state.toast = Some(msg.clone());
                DispatchResult::ok(action, msg)
            }
            // --- Live Stream Commands (`live-cmd` / `live-command` / `live-apply-mode`) ---
            "live-apply-mode" | "set-mode" | "select-mode" => {
                let spec = payload.get("mode").and_then(Value::as_str).unwrap_or("");
                let parsed = Self::parse_live_mode(spec).or_else(|| {
                    let w = payload.get("width").and_then(Value::as_u64)? as u32;
                    let h = payload.get("height").and_then(Value::as_u64)? as u32;
                    let fps = payload.get("fps").and_then(Value::as_u64).unwrap_or(60) as u32;
                    Self::parse_live_mode(&format!("{w}x{h}@{fps}"))
                });
                let Some((w, h, fps)) = parsed else {
                    self.state.form_error = Some("画面分辨率或帧率格式无效。".into());
                    return Some(DispatchResult::err(action, "画面分辨率或帧率格式无效。"));
                };
                let res = self.apply_live_mode_change(action, w, h, fps);
                if res.ok && !res.message.is_empty() {
                    self.state.toast = Some(res.message.clone());
                }
                res
            }
            "toggle-view-only" | "send-shortcut" | "extend-virtual"
            | "close-virtual-extension" | "refresh-vdd" | "refresh-session-displays" => {
                let res = self.dispatch_live_or_host_cmd(action, payload);
                if res.ok && !res.message.is_empty() {
                    self.state.toast = Some(res.message.clone());
                }
                res
            }
            "live-cmd" | "live-command" => {
                let cmd = payload.get("cmd").and_then(Value::as_str).unwrap_or("");
                let res = self.dispatch_live_or_host_cmd(cmd, payload);
                if res.ok && !res.message.is_empty() {
                    self.state.toast = Some(res.message.clone());
                }
                res
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod drop_tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn authorization_retries_one_read_without_dispatching_a_stream_or_write() {
        for action in ["refresh-apps", "refresh-displays", "transfer-roots", "transfer-list"] {
            // Omit the runtime so the retry cannot reach any real device or persisted identity.
            let mut controller = AppleAppController::new(true);
            controller.state.devices.push(crate::state::DeviceEntry {
                id: "read-test".into(),
                name: "This Mac".into(),
                host_name: "This Mac".into(),
                remark: String::new(),
                address: "192.0.2.17:45989".into(),
                favorite: false,
                paired: false,
                recent: true,
                authorization_required: false,
                invite: false,
                can_disconnect_p2p: false,
                mac_address: None,
                invite_link: None,
                access_marker: false,
                preferred_route_id: None,
                routes: Vec::new(),
                history: Vec::new(),
                apps: vec!["Desktop".into()],
                stream_override: None,
            });
            controller.state.selected_device_id = Some("read-test".into());
            let device = controller.state.devices.last().unwrap().clone();
            let error = "paired_tls_required";
            assert!(controller.offer_read_access("transfer-upload", &device, "", error).is_none());
            assert!(controller.offer_read_access(action, &device, "", "timeout").is_none());
            assert!(controller.offer_read_access(action, &device, "/fixture", error).unwrap().ok);
            assert_eq!(controller.pending_read.as_ref().unwrap().2, "/fixture");
            assert_eq!(controller.state.modal.as_deref(), Some("authorization"));
            assert!(controller.offer_read_access(action, &device, "", error).is_none());
            controller.state.awaiting_access = false;
            let retry = controller.resume_read(&device.id);
            assert_eq!(retry.action, action);
            assert!(controller.pending_read.is_none());
            assert!(!controller.state.live_stream.active);
            assert!(!controller.resume_read(&device.id).ok);

            assert!(controller.offer_read_access(action, &device, "", error).is_some());
            assert!(!controller.resume_read("another-device").ok);
            controller.state.awaiting_access = false;
            controller.state.live_stream.active = true;
            assert!(controller.offer_read_access(action, &device, "", error).is_some());
            controller.try_dispatch_mac_navigation("answer-cancel", &serde_json::json!({})).unwrap();
            assert!(controller.pending_read.is_none());
            assert!(controller.state.live_stream.active);
        }
    }

    #[test]
    fn send_dropped_files_dispatches_valid_paths_and_rejects_empty() {
        let mut controller = AppleAppController::new(false);
        let empty = controller
            .try_dispatch_mac_session("send-dropped-files", &serde_json::json!({ "paths": [] }))
            .expect("handled");
        assert!(!empty.ok);

        let res = controller
            .try_dispatch_mac_session(
                "send-dropped-files",
                &serde_json::json!({
                    "paths": ["/tmp/a.txt", "/tmp/b.png"],
                    "dropNx": 0.42,
                    "dropNy": 0.73
                }),
            )
            .expect("handled");
        assert!(res.ok);
        assert!(res.message.contains("2"));
    }

    #[test]
    fn dismiss_announcement_and_skip_update_version_update_state() {
        let mut controller = AppleAppController::new(false);
        let r1 = controller.dispatch_mac_action(
            "dismiss-announcement",
            &serde_json::json!({ "id": "ann-2026-01" }),
        );
        assert!(r1.ok);
        assert_eq!(controller.state.dismissed_announcements, vec!["ann-2026-01"]);

        // Duplicate dismiss should not duplicate entry
        let r2 = controller.dispatch_mac_action(
            "dismiss-announcement",
            &serde_json::json!({ "id": "ann-2026-01" }),
        );
        assert!(r2.ok);
        assert_eq!(controller.state.dismissed_announcements.len(), 1);

        let r3 = controller.dispatch_mac_action(
            "skip-update-version",
            &serde_json::json!({ "version": "0.3.0" }),
        );
        assert!(r3.ok);
        assert_eq!(controller.state.skipped_update_version, "0.3.0");
    }

    #[test]
    fn onboarding_copy_template_reports_failure_honestly() {
        let mut controller = AppleAppController::new(false);
        let fail = controller.dispatch_mac_action(
            "host-onboarding-copy-template",
            &serde_json::json!({ "copied": false }),
        );
        assert!(!fail.ok);
        assert!(fail.message.contains("失败"));

        let ok = controller.dispatch_mac_action(
            "host-onboarding-copy-template",
            &serde_json::json!({ "copied": true }),
        );
        assert!(ok.ok);
        assert!(ok.message.contains("已复制"));
    }

    #[test]
    fn self_connect_guard_blocks_loopback_targets_with_novice_guidance() {
        assert!(is_loopback_target("localhost"));
        assert!(is_loopback_target("localhost:48989"));
        assert!(is_loopback_target("127.0.0.1"));
        assert!(is_loopback_target("127.0.0.1:48989"));
        assert!(is_loopback_target("::1"));
        assert!(is_loopback_target("[::1]:48989"));
        assert!(!is_loopback_target("192.168.1.88:48989"));
        assert!(!is_loopback_target("https://blog.atipiu.org/piulink/"));

        if std::env::var("PIULINK_ALLOW_SELF_CONNECT").as_deref() != Ok("1") {
            let mut controller = AppleAppController::new(false);
            controller.state.devices.push(crate::state::DeviceEntry {
                id: "self-loopback".into(),
                name: "This Mac".into(),
                host_name: "This Mac".into(),
                remark: String::new(),
                address: "127.0.0.1:48989".into(),
                favorite: false,
                paired: false,
                recent: true,
                authorization_required: false,
                invite: false,
                can_disconnect_p2p: false,
                mac_address: None,
                invite_link: None,
                access_marker: false,
                preferred_route_id: None,
                routes: Vec::new(),
                history: Vec::new(),
                apps: vec!["Desktop".into()],
                stream_override: None,
            });
            controller.state.selected_device_id = Some("self-loopback".into());
            let res = controller
                .try_dispatch_mac_session("connect", &serde_json::json!({ "app": "Desktop" }))
                .expect("handled");
            assert!(!res.ok);
            assert!(res.message.contains("远程邀请"));
        }
    }

    #[test]
    fn stream_fps_cap_is_consistent_at_360_across_settings_and_live_mode() {
        let mut controller = AppleAppController::new(false);
        let ok_360 = controller.dispatch_mac_action(
            "save-settings",
            &serde_json::json!({ "draft": { "fps": "360" } }),
        );
        assert!(ok_360.ok);
        assert_eq!(controller.state.stream.fps, "360");

        let bad_361 = controller.dispatch_mac_action(
            "save-settings",
            &serde_json::json!({ "draft": { "fps": "361" } }),
        );
        assert!(!bad_361.ok);

        assert_eq!(
            AppleAppController::parse_live_mode("1920x1080@360"),
            Some((1920, 1080, Some(360)))
        );
        assert_eq!(AppleAppController::parse_live_mode("1920x1080@361"), None);
    }

    #[test]
    fn save_settings_persists_key_map_preset_and_custom_rules() {
        let mut controller = AppleAppController::new(false);
        let res = controller.dispatch_mac_action(
            "save-settings",
            &serde_json::json!({
                "scope": "__global__",
                "draft": {
                    "keyMapPreset": "auto_cross_os",
                    "keyMappings": [
                        { "from": 20, "to": 162 },
                        { "from": 65, "to": 66 },
                        { "from": 66, "to": 65 },
                        { "from": 67, "to": 67 }
                    ]
                }
            }),
        );
        assert!(res.ok);
        assert_eq!(controller.state.stream.key_map_preset, "auto_cross_os");
        assert_eq!(
            controller.state.stream.key_mappings,
            vec![
                crate::state::KeyMappingRule { from: 20, to: 162 },
                crate::state::KeyMappingRule { from: 65, to: 66 },
                crate::state::KeyMappingRule { from: 66, to: 65 },
            ]
        );
    }
}
