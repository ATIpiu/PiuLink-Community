use super::{AppleAppController, DispatchResult};
use crate::state::invite_join_url;
use serde_json::Value;
use uuid::Uuid;

impl AppleAppController {
    pub(super) fn try_dispatch_mac_host(
        &mut self,
        action: &str,
        payload: &Value,
    ) -> Option<DispatchResult> {
        Some(match action {
            // --- Host Service / Approval / Security / Port / Devices ---
            "host-toggle-service" | "host-toggle" => {
                // Host service is always-on once environment/permissions are ready; only start if not running.
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if !self.state.host_settings.running {
                        let port = self.state.host_settings.port;
                        let name = self.state.machine_name.clone();
                        if let Err(err) = rt.start_host(port, &name) {
                            self.state.host_summary.error = Some(err.clone());
                            self.state.host_settings.running = false;
                            return Some(DispatchResult::err(action, err));
                        }
                        self.state.host_summary.error = None;
                        self.state.host_settings.running = true;
                    }
                    rt.restore_host_access_and_p2p(&mut self.state);
                    return Some(DispatchResult::ok(action, "本机被控服务已保持常驻开启。"));
                }
                self.state.host_settings.running = true;
                DispatchResult::ok(action, "本机被控服务已保持常驻开启。")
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
                    return Some(DispatchResult::err(action, msg));
                }
                let p = port as u16;
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if self.state.host_settings.running {
                        rt.stop_host();
                        self.state.host_settings.running = false;
                    }
                    if let Err(err) = crate::mac_runtime::write_host_port(
                        &crate::mac_runtime::host_profile_dir(),
                        (p != 48989).then_some(p),
                    ) {
                        self.state.form_error = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
                    }
                    let name = self.state.machine_name.clone();
                    if rt.start_host(p, &name).is_ok() {
                        self.state.host_settings.running = true;
                        self.state.host_summary.error = None;
                        rt.restore_host_access_and_p2p(&mut self.state);
                    }
                }
                self.state.host_settings.port = p;
                self.state.host_settings.custom_port_enabled = p != 48989;
                self.state.host_settings.custom_port = (p != 48989).then_some(p);
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    let local_ips = crate::mac_runtime::local_rfc1918_ipv4s();
                    self.state.host_settings.addresses = if local_ips.is_empty() {
                        vec![format!("127.0.0.1:{p}")]
                    } else {
                        local_ips.iter().map(|ip| format!("{ip}:{p}")).collect()
                    };
                }
                DispatchResult::ok(action, format!("已应用主机端口 {p}。"))
            }
            "host-toggle-pwd" => {
                let next_enabled = !self.state.host_settings.password_enabled;
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.save_device_access(next_enabled, None, &mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
                    }
                    return Some(DispatchResult::ok(action, "已更新主机密码开关。"));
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
                    return Some(DispatchResult::err(action, msg));
                }
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if let Err(err) = rt.save_device_access(true, Some(pwd), &mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
                    }
                    if self.state.host_settings.running && !self.state.host_settings.invite_enabled {
                        let _ = rt.create_invite(&mut self.state);
                    }
                    self.state.host_settings.allow_public_direct = true;
                    self.state.host_settings.public_direct = true;
                    return Some(DispatchResult::ok(action, "已保存主机连接密码并自动开启 P2P 邀请。"));
                }
                self.state.host_settings.password_hash_set = true;
                self.state.host_settings.password_enabled = true;
                self.state.host_settings.has_password = true;
                self.state.host_settings.allow_public_direct = true;
                self.state.host_settings.public_direct = true;
                self.state.host_settings.invite_enabled = true;
                DispatchResult::ok(action, "已保存主机连接密码并自动开启 P2P 邀请。")
            }
            "host-approval-allow" | "host-approval-ignore" | "host-approval-trust" => {
                let Some(pending) = self.state.host_settings.pending_approval.clone() else {
                    return Some(DispatchResult::ok(action, "当前无待审批请求。"));
                };
                if action == "host-approval-trust" && !self.state.host_settings.has_password {
                    let msg = "未设置连接密码时无法永久信任设备，请先在「安全」页设置连接密码，或选择「仅本次允许」。";
                    self.state.form_error = Some(msg.into());
                    self.state.toast = Some(msg.into());
                    return Some(DispatchResult::err(action, msg));
                }
                if action == "host-approval-trust" && self.state.host_settings.has_password {
                    let supplied_pwd = payload
                        .get("password")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty());
                    let pre_verified = payload
                        .get("passwordVerified")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    #[cfg(target_os = "macos")]
                    if let Some(ref rt) = self.mac_rt {
                        if let Some(pwd) = supplied_pwd {
                            if let Err(err) = rt.verify_password(pwd) {
                                self.state.form_error = Some(err.clone());
                                return Some(DispatchResult::err(action, err));
                            }
                        } else {
                            let mut res = DispatchResult::err(action, "授予永久信任前必须先验证主机连接密码。");
                            res.requires_password_verification = true;
                            self.state.form_error = Some(res.message.clone());
                            return Some(res);
                        }
                    } else if !pre_verified && supplied_pwd.is_none() {
                        let mut res = DispatchResult::err(action, "授予永久信任前必须先验证主机连接密码。");
                        res.requires_password_verification = true;
                        self.state.form_error = Some(res.message.clone());
                        return Some(res);
                    }
                    #[cfg(not(target_os = "macos"))]
                    if !pre_verified && supplied_pwd.is_none() {
                        let mut res = DispatchResult::err(action, "授予永久信任前必须先验证主机连接密码。");
                        res.requires_password_verification = true;
                        self.state.form_error = Some(res.message.clone());
                        return Some(res);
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
                        return Some(DispatchResult::err(action, err));
                    }
                    return Some(DispatchResult::ok(action, format!("已处理「{}」的访问请求。", pending.device_name)));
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
                    return Some(DispatchResult::err(action, msg));
                }
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if let Err(err) = rt.create_invite(&mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
                    }
                    self.state.host_settings.allow_public_direct = true;
                    self.state.host_settings.public_direct = true;
                    return Some(DispatchResult::ok(action, "已开启主机邀请。"));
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
                // P2P invite stays enabled by default once host password is configured.
                if self.state.host_settings.has_password {
                    self.state.host_settings.invite_enabled = true;
                    self.state.host_settings.allow_public_direct = true;
                    self.state.host_settings.public_direct = true;
                }
                DispatchResult::ok(action, "P2P 跨网直连与邀请默认保持开启。")
            }
            "host-invite-rotate" => {
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if let Err(err) = rt.renew_or_rotate_invite(&mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
                    }
                    return Some(DispatchResult::ok(action, "已刷新主机邀请链接。"));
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
                        return Some(DispatchResult::err(action, err));
                    }
                }
                self.state.host_settings.active_session_peer = None;
                self.state.host_settings.active_stream_count = 0;
                DispatchResult::ok(action, "已断开当前串流会话。")
            }
            "host-rotate-temp-password" => {
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if let Err(err) = rt.rotate_temp_password(&mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
                    }
                    self.state.toast = Some("已刷新临时密码".into());
                    return Some(DispatchResult::ok(action, "已刷新临时密码。"));
                }
                const ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
                let bytes = Uuid::new_v4();
                let next: String = bytes
                    .as_bytes()
                    .iter()
                    .take(6)
                    .map(|b| ALPHABET[(*b as usize) % ALPHABET.len()] as char)
                    .collect();
                self.state.host_settings.temp_password = next;
                self.state.toast = Some("已刷新临时密码".into());
                DispatchResult::ok(action, "已刷新临时密码。")
            }
            "host-set-temp-password" => {
                let raw = payload
                    .get("password")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if raw.len() < 4 || raw.len() > 32 || raw.chars().any(|c| c.is_control()) {
                    let msg = "临时密码长度需在 4 到 32 个字符之间。".to_string();
                    self.state.form_error = Some(msg.clone());
                    return Some(DispatchResult::err(action, msg));
                }
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if let Err(err) = rt.set_temp_password(&raw, &mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
                    }
                    self.state.toast = Some("已更新临时密码".into());
                    return Some(DispatchResult::ok(action, "已更新临时密码。"));
                }
                self.state.host_settings.temp_password = raw;
                self.state.toast = Some("已更新临时密码".into());
                DispatchResult::ok(action, "已更新临时密码。")
            }
            "host-set-temp-password-rotation" => {
                let mode = payload
                    .get("mode")
                    .and_then(Value::as_str)
                    .unwrap_or("afterUse")
                    .to_string();
                let minutes = payload
                    .get("minutes")
                    .and_then(Value::as_u64)
                    .map(|n| n as u32);
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if let Err(err) = rt.set_temp_password_rotation(&mode, minutes, &mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
                    }
                    self.state.toast = Some("已更新临时密码切换策略".into());
                    return Some(DispatchResult::ok(action, "已更新临时密码切换策略。"));
                }
                self.state.host_settings.temp_password_rotation_mode = mode;
                if let Some(m) = minutes {
                    self.state.host_settings.temp_password_rotation_minutes = m;
                }
                self.state.toast = Some("已更新临时密码切换策略".into());
                DispatchResult::ok(action, "已更新临时密码切换策略。")
            }
            "host-copy-remote-code" => {
                let formatted =
                    piulink_tunnel::mobile_compat::format_remote_code(&self.state.host_settings.remote_code);
                self.state.toast = Some(if formatted.is_empty() {
                    "已复制本机远控码".into()
                } else {
                    format!("已复制本机远控码：{formatted}")
                });
                DispatchResult::ok(action, "已复制本机远控码。")
            }
            "host-copy-temp-password" => {
                self.state.toast = Some("已复制临时密码".into());
                DispatchResult::ok(action, "已复制临时密码。")
            }
            "host-invite-copy" | "host-copy-address" | "host-console" | "host-trusted-refresh" => {
                let mut res = DispatchResult::ok(action, format!("已执行 {action}。"));
                if action == "host-invite-copy" {
                    self.state.toast = Some("已复制邀请链接".into());
                } else if action == "host-copy-address" {
                    let addr = self
                        .state
                        .host_settings
                        .addresses
                        .first()
                        .cloned()
                        .unwrap_or_else(|| format!("127.0.0.1:{}", self.state.host_settings.port));
                    self.state.toast = Some(format!("已复制本机地址：{addr}"));
                } else if action == "host-console" {
                    let https_port = self.state.host_settings.port.saturating_sub(5);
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
                let next_enabled = self
                    .state
                    .host_settings
                    .authorized_devices
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| payload.get("enabled").and_then(Value::as_bool).unwrap_or(!d.enabled))
                    .unwrap_or_else(|| payload.get("enabled").and_then(Value::as_bool).unwrap_or(true));
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.set_device_enabled(id, next_enabled) {
                        let msg = format!("切换设备启用状态失败：{err}");
                        self.state.form_error = Some(msg.clone());
                        return Some(DispatchResult::err(action, msg));
                    }
                }
                if let Some(d) = self.state.host_settings.authorized_devices.iter_mut().find(|d| d.id == id) {
                    d.enabled = next_enabled;
                }
                DispatchResult::ok(action, "已切换设备启用状态。")
            }
            "host-paired-revoke" => {
                let id = payload.get("id").and_then(Value::as_str).unwrap_or("");
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.unpair_device(id) {
                        let msg = format!("移除已配对设备失败：{err}");
                        self.state.form_error = Some(msg.clone());
                        return Some(DispatchResult::err(action, msg));
                    }
                }
                self.state.host_settings.authorized_devices.retain(|d| d.id != id);
                DispatchResult::ok(action, "已移除已配对设备。")
            }
            "host-paired-revoke-all" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.unpair_all_devices() {
                        let msg = format!("清空已配对设备失败：{err}");
                        self.state.form_error = Some(msg.clone());
                        return Some(DispatchResult::err(action, msg));
                    }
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
                    return Some(DispatchResult::err(action, "缺少设备标识。"));
                }
                if !self.state.host_settings.has_password {
                    let msg = "请先设置主机访问密码，再将已配对设备设为永久信任。";
                    self.state.form_error = Some(msg.into());
                    return Some(DispatchResult::err(action, msg));
                }
                let Some(pwd) = payload
                    .get("password")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
                    let mut res =
                        DispatchResult::err(action, "授予永久信任前必须先验证主机连接密码。");
                    res.requires_password_verification = true;
                    self.state.form_error = Some(res.message.clone());
                    return Some(res);
                };
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.verify_password(pwd) {
                        self.state.form_error = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
                    }
                }
                #[cfg(not(target_os = "macos"))]
                let _ = pwd;
                let clean = Self::strip_device_prefix(raw);
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.grant_device_trust(clean, &mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
                    }
                    self.state.toast = Some("已将该设备设为永久信任".into());
                    return Some(DispatchResult::ok(action, "已将该设备设为永久信任。"));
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
                    return Some(DispatchResult::err(action, "缺少设备标识。"));
                }
                let clean = Self::strip_device_prefix(raw);
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.revoke_trusted(clean, &mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return Some(DispatchResult::err(action, err));
                    }
                    return Some(DispatchResult::ok(action, "已撤销信任，原有串流配对已保留。"));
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
                            return Some(DispatchResult::err(cmd, err));
                        }
                    }
                    self.state.host_settings.active_session_peer = None;
                    self.state.host_settings.active_stream_count = 0;
                    return Some(DispatchResult::ok(cmd, "已断开当前主机串流会话。"));
                }
                self.dispatch_live_or_host_cmd(cmd, payload)
            }
            _ => return None,
        })
    }
}
