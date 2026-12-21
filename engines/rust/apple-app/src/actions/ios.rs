use super::{AppleAppController, DispatchResult};
use crate::state::default_rendezvous_servers;
use serde_json::Value;

impl AppleAppController {
    pub(super) fn dispatch_ios_command_inner(&mut self, command: &str, payload: &Value) -> DispatchResult {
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
            "openAssistant" | "openDeviceRoutes" | "openFullSettings" | "openGestureGuide"
            | "openHistory" | "openLogs" | "openSetupWizard" | "openTailscale" | "openUpdates" => {
                self.state.modal = Some(command.to_owned());
                DispatchResult::ok(command, format!("已打开 {command}。"))
            }
            _ => DispatchResult::err(command, format!("未知 iOS 命令: {command}")),
        }
    }
}
