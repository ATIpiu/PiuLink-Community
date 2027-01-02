use super::{AppleAppController, DispatchResult};
use crate::state::default_rendezvous_servers;
use serde_json::Value;

impl AppleAppController {
    pub(super) fn dispatch_ios_command_inner(&mut self, command: &str, payload: &Value) -> DispatchResult {
        self.state.form_error = None;
        match command {
            "selectHost" => self.dispatch_mac_action("select", payload),
            "addManual" => self.dispatch_mac_action("save-new", payload),
            "connectByRemoteCode" | "connect-remote-code" => {
                let raw_code = payload
                    .get("code")
                    .or_else(|| payload.get("address"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if raw_code.is_empty() {
                    let msg = "请输入 9 位远程代码、IP 或邀请链接。";
                    self.state.form_error = Some(msg.into());
                    self.state.connecting = false;
                    return DispatchResult::err(command, msg);
                }
                if self.state.awaiting_access {
                    return DispatchResult::err(command, "正在等待访问授权。");
                }
                self.state.connecting = true;
                self.state.status = "正在解析远程代码并连接主机…".into();
                DispatchResult::ok(command, "已发起远程代码连接。")
            }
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
                let host_pref_prefix = format!("host:{}:", id.trim().to_ascii_lowercase());
                self.state.prefs.retain(|k, _| !k.starts_with(&host_pref_prefix));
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
            "submitAccessPassword" | "submitAccessPasswordWithRemember" => {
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
                    let bool_val = || {
                        val.as_bool().or_else(|| match val.as_str() {
                            Some("true") | Some("1") => Some(true),
                            Some("false") | Some("0") => Some(false),
                            _ => None,
                        })
                    };
                    let u64_val = || {
                        val.as_u64()
                            .or_else(|| val.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                    };
                    let mut is_host_scoped = false;
                    match key {
                        "matte_theme" => {
                            if let Some(t) = val.as_str() {
                                if matches!(t, "light" | "dark" | "system") {
                                    self.state.theme = t.to_owned();
                                }
                            }
                        }
                        "matte_transparent" => {
                            if let Some(v) = bool_val() {
                                self.state.user_transparent = v;
                            }
                        }
                        "matte_reduced_motion" => {
                            if let Some(v) = bool_val() {
                                self.state.user_reduced_motion = v;
                            }
                        }
                        "list_resolution" => {
                            is_host_scoped = true;
                            if let Some(v) = val.as_str() {
                                self.state.stream.resolution = v.to_owned();
                            }
                        }
                        "list_fps" => {
                            is_host_scoped = true;
                            if let Some(n) = u64_val() {
                                if (24..=240).contains(&n) {
                                    self.state.stream.fps = n.to_string();
                                }
                            }
                        }
                        "seekbar_bitrate_kbps" => {
                            is_host_scoped = true;
                            if let Some(n) = u64_val().and_then(|n| u32::try_from(n).ok()) {
                                self.state.stream.bitrate = n.clamp(500, 150_000);
                            }
                        }
                        "checkbox_auto_bitrate" => {
                            is_host_scoped = true;
                            if let Some(v) = bool_val() {
                                if v {
                                    if self.state.stream.bitrate_mode == "off" {
                                        self.state.stream.bitrate_mode = "balanced".into();
                                    }
                                } else {
                                    self.state.stream.bitrate_mode = "off".into();
                                }
                            }
                        }
                        "list_auto_bitrate_mode" => {
                            is_host_scoped = true;
                            if let Some(v) = val.as_str() {
                                if matches!(v, "smooth" | "balanced" | "quality" | "off") {
                                    self.state.stream.bitrate_mode = v.to_owned();
                                }
                            }
                        }
                        "video_format" => {
                            is_host_scoped = true;
                            if let Some(v) = val.as_str() {
                                self.state.stream.codec = v.to_owned();
                            }
                        }
                        "checkbox_enable_hdr" => {
                            is_host_scoped = true;
                            if let Some(v) = bool_val() {
                                self.state.stream.hdr = v;
                            }
                        }
                        "checkbox_enable_yuv444" => {
                            is_host_scoped = true;
                            if let Some(v) = bool_val() {
                                self.state.stream.yuv444 = v;
                            }
                        }
                        "list_color_range" => {
                            is_host_scoped = true;
                            if let Some(v) = val.as_str() {
                                if matches!(v, "auto" | "limited" | "full") {
                                    self.state.stream.color_range = v.to_owned();
                                }
                            }
                        }
                        "checkbox_smart_display" => {
                            is_host_scoped = true;
                            if let Some(v) = bool_val() {
                                self.state.stream.smart_display = v;
                            }
                        }
                        "checkbox_portrait_super_screen" => {
                            is_host_scoped = true;
                            if let Some(v) = bool_val() {
                                self.state.stream.portrait_super_screen = v;
                            }
                        }
                        "checkbox_hold_loss_quality" => {
                            is_host_scoped = true;
                            if let Some(v) = bool_val() {
                                self.state.stream.hold_quality_on_loss = v;
                            }
                        }
                        "checkbox_frame_pacing" => {
                            is_host_scoped = true;
                            if let Some(v) = bool_val() {
                                self.state.stream.frame_pacing = v;
                            }
                        }
                        "list_audio_channel" => {
                            is_host_scoped = true;
                            if let Some(v) = val.as_str() {
                                self.state.stream.audio_mode = match v {
                                    "2.0" | "stereo" => "stereo".into(),
                                    "5.1" => "5.1".into(),
                                    "7.1" => "7.1".into(),
                                    _ => self.state.stream.audio_mode.clone(),
                                };
                            }
                        }
                        "checkbox_host_audio" => {
                            is_host_scoped = true;
                            if let Some(v) = bool_val() {
                                self.state.stream.audio_on_host = v;
                            }
                        }
                        "checkbox_touchscreen_trackpad" => {
                            is_host_scoped = true;
                            if let Some(v) = bool_val() {
                                self.state.stream.desktop_mouse = v;
                            }
                        }
                        "checkbox_absolute_mouse_mode" => {
                            is_host_scoped = true;
                            if let Some(v) = bool_val() {
                                self.state.stream.desktop_mouse = !v;
                            }
                        }
                        "checkbox_multi_controller" => {
                            is_host_scoped = true;
                            if let Some(v) = bool_val() {
                                self.state.stream.multiple_gamepads = v;
                            }
                        }
                        "checkbox_swap_gamepad_face_buttons" => {
                            is_host_scoped = true;
                            if let Some(v) = bool_val() {
                                self.state.stream.swap_gamepad_face_buttons = v;
                            }
                        }
                        "list_onscreen_controls" => {
                            is_host_scoped = true;
                            if let Some(level) = u64_val() {
                                if level <= 3 {
                                    self.state.stream.show_virtual_gamepad = level > 0;
                                }
                            }
                        }
                        "host_gamepad_mode" => {
                            is_host_scoped = true;
                            if let Some(v) = val.as_str() {
                                self.state.stream.host_gamepad = match v {
                                    "host" | "default" => "default".into(),
                                    "xbox" | "x360" => "x360".into(),
                                    "ps" | "ds5" => "ds5".into(),
                                    "ds4" => "ds4".into(),
                                    _ => self.state.stream.host_gamepad.clone(),
                                };
                            }
                        }
                        "host_microphone_backend" => {
                            is_host_scoped = true;
                            if let Some(v) = val.as_str() {
                                self.state.stream.host_microphone = match v {
                                    "host" | "auto" => "auto".into(),
                                    "wasapi" => "wasapi".into(),
                                    "usbip" => "usbip".into(),
                                    _ => self.state.stream.host_microphone.clone(),
                                };
                            }
                        }
                        "checkbox_privacy_screen" => {
                            is_host_scoped = true;
                            if let Some(v) = bool_val() {
                                self.state.stream.privacy_screen = v;
                            }
                        }
                        "checkbox_enable_perf_overlay" => {
                            if let Some(v) = bool_val() {
                                self.state.stream.show_perf_overlay = v;
                            }
                        }
                        "list_hud_mode" => {
                            if let Some(v) = val.as_str() {
                                if matches!(v, "off" | "simple" | "detailed") {
                                    self.state.stream.show_perf_overlay = v != "off";
                                }
                            }
                        }
                        _ => {}
                    }
                    let explicit_host = payload
                        .get("hostUuid")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(|s| s.trim().to_ascii_lowercase());
                    if is_host_scoped {
                        if let Some(host_id) = explicit_host.or_else(|| {
                            self.state
                                .selected_device_id
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .map(|s| s.trim().to_ascii_lowercase())
                        }) {
                            self.state
                                .prefs
                                .insert(format!("host:{host_id}:{key}"), val.clone());
                        }
                    }
                    self.state.prefs.insert(key.to_owned(), val);
                }
                DispatchResult::ok(command, "已保存偏好设置。")
            }
            "resetHostPrefs" => {
                let target_host = payload
                    .get("hostUuid")
                    .or_else(|| payload.get("id"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.trim().to_ascii_lowercase())
                    .or_else(|| {
                        self.state
                            .selected_device_id
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                            .map(|s| s.trim().to_ascii_lowercase())
                    });
                if let Some(host_id) = target_host {
                    let prefix = format!("host:{host_id}:");
                    self.state.prefs.retain(|k, _| !k.starts_with(&prefix));
                }
                DispatchResult::ok(command, "已重置该主机专属偏好设置。")
            }
            "setSettingsScope" => {
                let scope = payload
                    .get("scope")
                    .or_else(|| payload.get("hostUuid"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("__global__");
                self.state
                    .prefs
                    .insert("ios_settings_scope".into(), Value::String(scope.to_owned()));
                DispatchResult::ok(command, "已切换设置作用范围。")
            }
            "openExternalUrl" => {
                let url = payload.get("url").and_then(Value::as_str).unwrap_or("");
                if !url.starts_with("https://") {
                    return DispatchResult::err(command, "外部链接协议无效，仅支持 HTTPS 链接。");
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ios_set_pref_wires_stream_settings_and_isolates_per_host() {
        let mut ctrl = AppleAppController::new(true);
        ctrl.state.selected_device_id = Some("Host-A".into());

        let r1 = ctrl.dispatch_ios_command_inner(
            "setPref",
            &json!({ "key": "checkbox_smart_display", "value": false }),
        );
        assert!(r1.ok);
        assert!(!ctrl.state.stream.smart_display);
        assert_eq!(
            ctrl.state.prefs.get("host:host-a:checkbox_smart_display"),
            Some(&json!(false))
        );

        let r2 = ctrl.dispatch_ios_command_inner(
            "setPref",
            &json!({ "key": "checkbox_hold_loss_quality", "value": true }),
        );
        assert!(r2.ok);
        assert!(ctrl.state.stream.hold_quality_on_loss);

        let r3 = ctrl.dispatch_ios_command_inner(
            "setPref",
            &json!({ "key": "host_gamepad_mode", "value": "ps" }),
        );
        assert!(r3.ok);
        assert_eq!(ctrl.state.stream.host_gamepad, "ds5");

        let r4 = ctrl.dispatch_ios_command_inner(
            "setPref",
            &json!({ "key": "host_microphone_backend", "value": "usbip" }),
        );
        assert!(r4.ok);
        assert_eq!(ctrl.state.stream.host_microphone, "usbip");

        let r5 = ctrl.dispatch_ios_command_inner(
            "setPref",
            &json!({ "key": "list_fps", "value": "120" }),
        );
        assert!(r5.ok);
        assert_eq!(ctrl.state.stream.fps, "120");

        let r6 = ctrl.dispatch_ios_command_inner(
            "setPref",
            &json!({ "key": "list_hud_mode", "value": "detailed" }),
        );
        assert!(r6.ok);
        assert!(ctrl.state.stream.show_perf_overlay);

        // Removing the host purges its scoped preference entries.
        let rm = ctrl.dispatch_ios_command_inner("removeComputer", &json!({ "id": "Host-A" }));
        assert!(rm.ok);
        assert!(ctrl
            .state
            .prefs
            .get("host:host-a:checkbox_smart_display")
            .is_none());
    }

    #[test]
    fn ios_connect_by_remote_code_validates_input_and_updates_state() {
        let mut ctrl = AppleAppController::new(true);
        let empty = ctrl.dispatch_ios_command_inner(
            "connectByRemoteCode",
            &json!({ "code": "   ", "password": "secret" }),
        );
        assert!(!empty.ok);
        assert!(!ctrl.state.connecting);
        assert!(ctrl.state.form_error.is_some());

        let ok = ctrl.dispatch_ios_command_inner(
            "connectByRemoteCode",
            &json!({ "code": "123 456 789", "password": "secret" }),
        );
        assert!(ok.ok);
        assert!(ctrl.state.connecting);
        assert!(ctrl.state.form_error.is_none());
    }
}
