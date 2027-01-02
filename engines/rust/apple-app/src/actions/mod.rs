use crate::state::AppleAppState;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) mod helpers;
mod ios;
mod live_host_cmd;
mod mac_devices;
mod mac_host;
mod mac_navigation;
mod mac_session;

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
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
            data: None,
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
            data: None,
        }
    }
}

pub struct AppleAppController {
    pub state: AppleAppState,
    #[cfg(target_os = "macos")]
    mac_rt: Option<crate::mac_runtime::MacRuntime>,
    pending_connect_app: Option<String>,
    // Only explicit read operations can be resumed. Never retain a password or upload path.
    pending_read: Option<(String, String, String)>,
    pending_connect_device_id: Option<String>,
    active_stream_device_id: Option<String>,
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
            pending_connect_app: None,
            pending_read: None,
            pending_connect_device_id: None,
            active_stream_device_id: None,
        }
    }

    pub fn poll_background_updates(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        {
            if let Some(exit_err) = self
                .mac_rt
                .as_mut()
                .and_then(|rt| rt.check_stream_exited())
            {
                if self.state.live_stream.active || self.state.live_stream.available {
                    self.active_stream_device_id = None;
                    self.state.live_stream.active = false;
                    self.state.live_stream.available = false;
                    if self.state.modal.as_deref() == Some("live-stream") {
                        self.state.modal = None;
                    }
                    if let Some(err) = exit_err {
                        self.state.form_error = Some(err.clone());
                        self.state.status = err;
                    } else {
                        self.state.status = "串流已断开。".into();
                    }
                    self.state.sync_projections();
                    return true;
                }
            }
            let dirty = self.mac_rt.as_ref().is_some_and(|rt| rt.poll_dirty());
            if dirty {
                if let Some(ref rt) = self.mac_rt {
                    rt.sync_from_shared(&mut self.state);
                }
                if let Some(diag_res) = self
                    .mac_rt
                    .as_ref()
                    .and_then(|rt| rt.take_diagnostics_upload_result())
                {
                    match diag_res {
                        Ok(receipt) => {
                            let base_summary = self
                                .state
                                .diagnostics_summary
                                .split(" · 最近上传回执：")
                                .next()
                                .unwrap_or(&self.state.diagnostics_summary)
                                .to_owned();
                            self.state.diagnostics_summary =
                                format!("{base_summary} · 最近上传回执：{receipt}");
                            let msg = format!("脱敏诊断摘要已上传，20 位回执编号：{receipt}");
                            self.state.toast = Some(msg.clone());
                            self.state.status = msg;
                        }
                        Err(err) => {
                            let msg = format!(
                                "上传脱敏诊断摘要失败：{err}（可改用「导出诊断报告」保存到本地）"
                            );
                            self.state.toast = Some(msg.clone());
                            self.state.form_error = Some(msg);
                        }
                    }
                }
                let approval_res = self
                    .mac_rt
                    .as_mut()
                    .and_then(|rt| rt.take_approval_auth_result());
                if let Some(res) = approval_res {
                    if self.state.awaiting_access {
                        match res {
                            Ok(auth) if auth.status == "Authorized" => {
                                let app_name = self
                                    .pending_connect_app
                                    .take()
                                    .unwrap_or_else(|| "Desktop".into());
                                let target_dev_id = self.pending_connect_device_id.take();
                                self.state.awaiting_access = false;
                                self.state.modal = None;
                                self.state.prompt = None;
                                self.state.form_error = None;
                                let target_dev = target_dev_id
                                    .as_deref()
                                    .and_then(|id| self.state.devices.iter().find(|d| d.id == id).cloned());
                                if self.pending_read.is_some() {
                                    if let Some(dev) = target_dev {
                                        let reply = self.resume_read(&dev.id);
                                        self.state.status = reply.message;
                                    } else {
                                        self.pending_read = None;
                                        self.state.status = "原目标设备已变更，已取消读取。".into();
                                    }
                                } else if let Some(dev_clone) = target_dev {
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
                                            self.state.status = err;
                                        } else {
                                            self.active_stream_device_id = Some(dev_clone.id.clone());
                                            self.state.live_stream.active = true;
                                            self.state.live_stream.available = true;
                                            self.state.connecting = false;
                                            self.state.status = "主机已批准，正在连接串流。".into();
                                        }
                                    }
                                } else {
                                    self.state.connecting = false;
                                    self.state.status = "原目标设备已变更，已取消启动".into();
                                }
                            }
                            Ok(auth) => {
                                let msg = match auth.status.as_str() {
                                    "Declined" => "对方主机拒绝了本次连接请求。",
                                    "ApprovalTimeout" | "ApprovalTimedOut" => "主机确认超时，请输入连接密码或重试。",
                                    _ => "等待主机确认已结束，请输入连接密码。",
                                };
                                if let Some(ref mut p) = self.state.prompt {
                                    p.waiting = false;
                                    p.error = Some(msg.into());
                                }
                                self.state.status = msg.into();
                            }
                            Err(err) => {
                                if let Some(ref mut p) = self.state.prompt {
                                    p.waiting = false;
                                    p.error = Some(err.clone());
                                }
                                self.state.status = err;
                            }
                        }
                    }
                }
                self.state.sync_projections();
                return true;
            }
        }
        false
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
                    | "save-found"
                    | "delete"
                    | "remove"
                    | "save-remark"
                    | "save-address"
                    | "save-settings"
                    | "reset-host-settings"
                    | "save-custom-port"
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
            if let Err(err) = crate::mac_runtime::save_hosts_json(&self.state.devices, &self.state.stream) {
                let msg = format!("保存配置失败：{err}");
                self.state.form_error = Some(msg.clone());
                self.state.status = msg.clone();
                self.state.sync_projections();
                return DispatchResult::err(action, msg);
            }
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
        if let Some(res) = self.try_dispatch_mac_navigation(action, payload) {
            return res;
        }
        if let Some(res) = self.try_dispatch_mac_devices(action, payload) {
            return res;
        }
        if let Some(res) = self.try_dispatch_mac_session(action, payload) {
            return res;
        }
        if let Some(res) = self.try_dispatch_mac_host(action, payload) {
            return res;
        }
        DispatchResult::err(action, format!("未知操作: {action}"))
    }

    pub fn dispatch_live_or_host_cmd(&mut self, cmd: &str, payload: &Value) -> DispatchResult {
        let res = self.dispatch_live_or_host_cmd_inner(cmd, payload);
        self.state.sync_projections();
        res
    }

    /// Dispatches EVERY iOS PLMatteWebActions command (all 27 iOS commands).
    pub fn dispatch_ios_command(&mut self, command: &str, payload: &Value) -> DispatchResult {
        let res = self.dispatch_ios_command_inner(command, payload);
        self.state.sync_projections();
        res
    }
}
