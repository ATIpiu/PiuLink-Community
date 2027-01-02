use super::{AppleAppController, DispatchResult};
use crate::state::MenuPosition;
use serde_json::Value;

impl AppleAppController {
    pub(super) fn try_dispatch_mac_navigation(
        &mut self,
        action: &str,
        payload: &Value,
    ) -> Option<DispatchResult> {
        Some(match action {
            // --- Navigation / Modals / Window Chrome ---
            "close" | "home-view" | "answer-cancel" | "cancel-startup" => {
                if self.state.modal.as_deref() == Some("host-onboarding") {
                    #[cfg(target_os = "macos")]
                    {
                        let _ = crate::mac_runtime::persistence::write_host_onboarding_completed(true);
                    }
                    self.state.host_onboarding_allow_skip = true;
                }
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    rt.cancel_background_approval();
                    if action == "cancel-startup" && self.pending_read.is_none() {
                        rt.stop_stream();
                        self.state.live_stream.active = false;
                        self.state.live_stream.available = false;
                    }
                }
                self.pending_read = None;
                self.pending_connect_app = None;
                self.pending_connect_device_id = None;
                self.state.modal = None;
                self.state.active_view = "home".into();
                self.state.menu = None;
                self.state.prompt = None;
                self.state.awaiting_access = false;
                self.state.connecting = false;
                DispatchResult::ok(action, if action == "home-view" { "已返回设备主页。" } else { "已关闭弹窗或取消当前操作。" })
            }
            "host-onboarding-open" => {
                if !self.state.is_ios {
                    self.state.menu = None;
                    self.state.modal = Some("host-onboarding".into());
                    self.state.host_onboarding_allow_skip = true;
                }
                DispatchResult::ok(action, "已打开本机被控端新手引导。")
            }
            "host-onboarding-step" => {
                DispatchResult::ok(action, "已更新新手引导状态。")
            }
            "host-onboarding-complete" => {
                #[cfg(target_os = "macos")]
                {
                    let _ = crate::mac_runtime::persistence::write_host_onboarding_completed(true);
                }
                self.state.modal = None;
                self.state.host_onboarding_allow_skip = true;
                self.state.toast = Some("已完成被控端新手引导，随时可在设置菜单重新查看。".into());
                DispatchResult::ok(action, "已完成被控端新手引导。")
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
            "about" | "history" | "new" | "apps" | "routes" | "edit-address"
            | "remark" => {
                self.state.menu = None;
                self.state.modal = Some(action.to_owned());
                DispatchResult::ok(action, format!("已打开 {action}。"))
            }
            "displays" => {
                self.state.menu = None;
                self.state.modal = Some("displays".into());
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() && self.selected_device().is_some() {
                    let _ = self.try_dispatch_mac_session("refresh-displays", payload);
                }
                DispatchResult::ok(action, "已打开 displays。")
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
            "diagnostics" | "logs" | "link" | "qr" | "key-mappings"
            | "native-settings" | "live-stream-mode" => {
                let mut res = DispatchResult::ok(action, format!("已执行 {action}。"));
                if action == "diagnostics" || action == "logs" {
                    let already_diag = (self.state.modal.as_deref() == Some("settings") || self.state.active_view == "settings")
                        && self.state.settings_scope == "client"
                        && matches!(self.state.settings_tab.as_str(), "diagnostics" | "appearance");
                    let force_upload = payload
                        .get("confirmUpload")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let user_desc = payload.get("description").and_then(Value::as_str);
                    self.state.modal = Some("settings".into());
                    self.state.settings_scope = "client".into();
                    self.state.settings_tab = "diagnostics".into();
                    let _ = (already_diag, force_upload, user_desc);
                    #[cfg(target_os = "macos")]
                    if let Some(rt) = self.mac_rt.as_mut() {
                        rt.refresh_diagnostics_summary(&mut self.state);
                        self.state.logs_text = rt.read_recent_logs();
                        if action == "logs" && already_diag {
                            let log_file = rt.ensure_host_log_file();
                            res.external_url = Some(format!("file://{}", log_file.display()));
                            self.state.toast = Some("已在系统默认应用中打开主机日志文件。".into());
                        } else if action == "diagnostics" && (already_diag || force_upload) {
                            let paired_target_raw = self
                                .active_stream_device_id
                                .as_deref()
                                .or(self.state.selected_device_id.as_deref())
                                .and_then(|id| self.state.devices.iter().find(|d| d.id == id))
                                .filter(|d| d.paired)
                                .map(|d| {
                                    d.preferred_route_id
                                        .as_deref()
                                        .and_then(|rid| d.routes.iter().find(|r| r.id == rid))
                                        .map(|r| r.address.as_str())
                                        .or_else(|| {
                                            d.routes
                                                .iter()
                                                .find(|r| r.active)
                                                .map(|r| r.address.as_str())
                                        })
                                        .unwrap_or(d.address.as_str())
                                        .trim()
                                        .to_owned()
                                });
                            let started = rt.start_background_diagnostics_upload(
                                &self.state,
                                user_desc,
                                paired_target_raw,
                            );
                            let msg = if started {
                                "正在后台上传脱敏诊断摘要…".to_owned()
                            } else {
                                "脱敏诊断摘要正在后台上传中，请稍候…".to_owned()
                            };
                            self.state.toast = Some(msg.clone());
                            res.message = msg;
                        }
                    }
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
                        return Some(DispatchResult::err(action, "App Store 版本不支持应用内更新。"));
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
            "nav-view" => {
                if let Some(view) = payload.get("tab").or_else(|| payload.get("view")).and_then(Value::as_str) {
                    if matches!(view, "home" | "host" | "transfer" | "settings") {
                        self.state.active_view = view.to_owned();
                    }
                }
                DispatchResult::ok(action, "已切换主视图。")
            }
            "close-local-modal" | "open-gesture-guide" | "open-self-check" | "live-toggle-guide" => {
                DispatchResult::ok(action, "已更新本地弹窗状态。")
            }
            "add-custom-shortcut"
            | "delete-custom-shortcut"
            | "toggle-sc-mod"
            | "apply-custom-fps"
            | "apply-custom-res"
            | "set-res-pill"
            | "set-stream-pill"
            | "hero-clear-history"
            | "hero-connect-history"
            | "hero-pick-history"
            | "hero-remove-history"
            | "hero-toggle-history"
            | "hero-toggle-pwd"
            | "host-cancel-temp-password"
            | "host-edit-temp-password"
            | "host-save-temp-password"
            | "host-save-temp-password-rotation"
            | "host-onboarding-step"
            | "select-menu"
            | "host-create-vdd"
            | "live-apply-custom-mode"
            | "live-display-mode"
            | "live-fps-pill"
            | "live-open-transfer"
            | "live-refresh-displays"
            | "live-res-pill"
            | "live-toggle-view-only"
            | "transfer-nav"
            | "transfer-refresh"
            | "transfer-send-file"
            | "transfer-send-folder" => DispatchResult::ok(action, "已处理前端交互操作。"),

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
            _ => return None,
        })
    }
}
