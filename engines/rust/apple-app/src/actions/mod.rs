use crate::state::AppleAppState;
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod helpers;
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
    pending_connect_app: Option<String>,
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
