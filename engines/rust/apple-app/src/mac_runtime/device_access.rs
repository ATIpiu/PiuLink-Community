use super::host_ipc::{AccessReplyJson, DeviceReplyJson, PasswordVerifyReplyJson};
use super::MacRuntime;
use crate::state::{AppleAppState, AuthorizedDevice};
use serde_json::{json, Value};

impl MacRuntime {
    pub fn refresh_device_access(&self, state: &mut AppleAppState) -> Result<(), String> {
        let json_str = self.send_ipc("Device access reply ", |id| format!("device-access {id}"))?;
        self.apply_access_reply(&json_str, state)?;
        if let Ok(dev_json) = self.send_ipc("Device reply ", |id| format!("devices {id}")) {
            self.apply_device_reply(&dev_json, state);
        }
        Ok(())
    }

    pub fn save_device_access(&self, enabled: bool, password: Option<&str>, state: &mut AppleAppState) -> Result<(), String> {
        let payload = zeroize::Zeroizing::new(
            serde_json::to_string(&json!({ "enabled": enabled, "password": password }))
                .map_err(|_| "序列化设备访问设置失败。".to_owned())?,
        );
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("device-access-set {id} {}", payload.as_str())
        })?;
        self.apply_access_reply(&json_str, state)
    }

    pub fn verify_password(&self, password: &str) -> Result<(), String> {
        let payload = zeroize::Zeroizing::new(
            serde_json::to_string(&json!({ "password": password }))
                .map_err(|_| "序列化密码验证请求失败。".to_owned())?,
        );
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("device-access-verify-password {id} {}", payload.as_str())
        })?;
        let reply: PasswordVerifyReplyJson =
            serde_json::from_str(&json_str).map_err(|e| format!("解析密码验证响应失败：{e}"))?;
        if reply.ok {
            Ok(())
        } else {
            Err(reply.error.unwrap_or_else(|| "连接密码不正确。".into()))
        }
    }

    pub fn decide_approval(&self, approval_id: &str, decision: &str, state: &mut AppleAppState) -> Result<(), String> {
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("device-access-decide {id} {approval_id} {decision}")
        })?;
        {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.pending_approval = None;
            g.needs_device_refresh = true;
        }
        state.host_settings.pending_approval = None;
        self.apply_access_reply(&json_str, state)
    }

    pub fn revoke_trusted(&self, fingerprint: &str, state: &mut AppleAppState) -> Result<(), String> {
        let fp = fingerprint.trim().to_ascii_uppercase();
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("device-access-revoke-trust {id} {fp}")
        })?;
        let res = self.apply_access_reply(&json_str, state);
        if res.is_err() {
            // Sync UI with current host state even if trust was already inactive/revoked.
            if let Ok(fresh) = self.send_ipc("Device access reply ", |id| {
                format!("device-access {id}")
            }) {
                let _ = self.apply_access_reply(&fresh, state);
            }
        }
        res
    }

    pub fn grant_device_trust(&self, device_id: &str, state: &mut AppleAppState) -> Result<(), String> {
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("device-access-grant-trust {id} {device_id}")
        })?;
        self.apply_access_reply(&json_str, state)
    }

    pub fn rotate_temp_password(&mut self, state: &mut AppleAppState) -> Result<(), String> {
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("rotate-temp-password {id}")
        })?;
        self.apply_access_reply(&json_str, state)
    }

    pub fn set_temp_password(&mut self, password: &str, state: &mut AppleAppState) -> Result<(), String> {
        let payload = serde_json::json!({ "password": password }).to_string();
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("set-temp-password {id} {payload}")
        })?;
        self.apply_access_reply(&json_str, state)
    }

    pub fn set_temp_password_rotation(
        &mut self,
        mode: &str,
        minutes: Option<u32>,
        state: &mut AppleAppState,
    ) -> Result<(), String> {
        let mut obj = serde_json::json!({ "mode": mode });
        if let Some(m) = minutes {
            obj["minutes"] = serde_json::json!(m);
        }
        let payload = obj.to_string();
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("set-temp-password-rotation {id} {payload}")
        })?;
        self.apply_access_reply(&json_str, state)
    }

    pub(super) fn apply_access_reply(&self, json_str: &str, state: &mut AppleAppState) -> Result<(), String> {
        apply_access_reply_json(json_str, state)
    }

    pub(super) fn apply_device_reply(&self, json_str: &str, state: &mut AppleAppState) {
        apply_device_reply_json(json_str, state);
    }

    pub fn reveal_device_access_password(&self) -> Result<String, String> {
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("device-access-reveal-password {id}")
        })?;
        let val: Value = serde_json::from_str(&json_str).unwrap_or(Value::Null);
        val.get("settings")
            .and_then(|s| s.get("currentPassword"))
            .or_else(|| val.get("currentPassword"))
            .or_else(|| val.get("password"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| "主机未设置连接密码。".to_owned())
    }

    pub fn set_device_enabled(&self, dev_id: &str, enabled: bool) -> Result<(), String> {
        let reply = self.send_ipc("Device reply ", |id| {
            format!("device-enabled {id} {dev_id} {}", if enabled { "true" } else { "false" })
        })?;
        ensure_ipc_ok(&reply)
    }

    pub fn unpair_device(&self, dev_id: &str) -> Result<(), String> {
        let reply = self.send_ipc("Device reply ", |id| format!("unpair {id} {dev_id}"))?;
        ensure_ipc_ok(&reply)
    }

    pub fn unpair_all_devices(&self) -> Result<(), String> {
        let reply = self.send_ipc("Device reply ", |id| format!("unpair-all {id}"))?;
        ensure_ipc_ok(&reply)
    }

    pub fn set_session_guardian(&self, enabled: bool) -> Result<(), String> {
        let reply = self.send_ipc("Session reply ", |id| {
            format!("session-guardian {id} {}", if enabled { "true" } else { "false" })
        })?;
        ensure_ipc_ok(&reply)
    }

    pub fn set_super_screen_isolate(&self, enabled: bool) -> Result<bool, String> {
        let json_str = self.send_ipc("Super screen isolate reply ", |id| {
            format!("super-screen-isolate {id} {}", if enabled { "true" } else { "false" })
        })?;
        let val: Value = serde_json::from_str(&json_str)
            .map_err(|e| format!("解析超级屏隔离响应失败：{e}"))?;
        if val.get("ok").and_then(Value::as_bool) == Some(false) {
            let err = val
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("主机未接受超级屏隔离设置。")
                .to_owned();
            return Err(err);
        }
        Ok(val.get("enabled").and_then(Value::as_bool).unwrap_or(enabled))
    }

    fn apply_virtual_displays_reply(
        json_str: &str,
        state: &mut AppleAppState,
    ) -> Result<Vec<crate::state::VirtualDisplayEntry>, String> {
        let val: Value = serde_json::from_str(json_str)
            .map_err(|e| format!("解析虚拟显示器响应失败：{e}"))?;
        if val.get("ok").and_then(Value::as_bool) == Some(false) {
            let msg = val
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("虚拟显示器操作失败。")
                .to_owned();
            return Err(msg);
        }
        let arr_opt = val
            .get("displays")
            .or_else(|| val.get("virtualDisplays"))
            .and_then(Value::as_array)
            .or_else(|| val.as_array());
        if let Some(arr) = arr_opt {
            let list: Vec<crate::state::VirtualDisplayEntry> = arr
                .iter()
                .filter_map(|item| {
                    let id = item
                        .get("id")
                        .and_then(|v| {
                            v.as_u64()
                                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
                        })? as u32;
                    let width = item.get("width").and_then(Value::as_u64).unwrap_or(1920) as u32;
                    let height = item.get("height").and_then(Value::as_u64).unwrap_or(1080) as u32;
                    let fps = item
                        .get("fps")
                        .or_else(|| item.get("refreshRate"))
                        .and_then(Value::as_u64)
                        .unwrap_or(60) as u32;
                    Some(crate::state::VirtualDisplayEntry {
                        id,
                        width,
                        height,
                        fps,
                    })
                })
                .collect();
            state.host_settings.virtual_displays = list.clone();
            return Ok(list);
        }
        Ok(state.host_settings.virtual_displays.clone())
    }

    pub fn list_host_virtual_displays(
        &self,
        state: &mut AppleAppState,
    ) -> Result<Vec<crate::state::VirtualDisplayEntry>, String> {
        let json_str = self.send_ipc("Virtual displays reply ", |id| format!("virtual-list {id}"))?;
        Self::apply_virtual_displays_reply(&json_str, state)
    }

    pub fn create_host_virtual_display(
        &self,
        width: u32,
        height: u32,
        fps: u32,
        state: &mut AppleAppState,
    ) -> Result<Vec<crate::state::VirtualDisplayEntry>, String> {
        let json_str = self.send_ipc("Virtual displays reply ", |id| {
            format!("virtual-create {id} {width} {height} {fps}")
        })?;
        let parsed = Self::apply_virtual_displays_reply(&json_str, state)?;
        // Refresh full list in case the create reply only returned `{ ok: true, id: ... }`
        let _ = self.list_host_virtual_displays(state);
        Ok(if state.host_settings.virtual_displays.is_empty() {
            parsed
        } else {
            state.host_settings.virtual_displays.clone()
        })
    }

    pub fn remove_host_virtual_display(
        &self,
        disp_id: u32,
        state: &mut AppleAppState,
    ) -> Result<Vec<crate::state::VirtualDisplayEntry>, String> {
        let json_str = self.send_ipc("Virtual displays reply ", |id| {
            format!("virtual-remove {id} {disp_id}")
        })?;
        let _ = Self::apply_virtual_displays_reply(&json_str, state)?;
        let _ = self.list_host_virtual_displays(state);
        Ok(state.host_settings.virtual_displays.clone())
    }

    pub fn disconnect_session(&self) -> Result<(), String> {
        let status = self.send_ipc("Session reply ", |id| format!("session {id}"))?;
        ensure_ipc_ok(&status)?;
        let snapshot: Value = serde_json::from_str(&status).map_err(|e| e.to_string())?;
        let session = snapshot.pointer("/session/id").and_then(Value::as_str)
            .and_then(|id| uuid::Uuid::parse_str(id).ok())
            .ok_or_else(|| "当前没有活跃的远端串流会话。".to_owned())?;
        let reply = self.send_ipc("Session reply ", |id| format!("disconnect-session {id} {session}"))?;
        ensure_ipc_ok(&reply)
    }
}

fn ensure_ipc_ok(reply: &str) -> Result<(), String> {
    let val: Value =
        serde_json::from_str(reply).map_err(|e| format!("解析主机响应失败：{e}"))?;
    if val.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(())
    } else {
        let err = val
            .get("error")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("主机未接受操作。")
            .to_owned();
        Err(err)
    }
}

fn cert_fp_matches(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && a.eq_ignore_ascii_case(b)
}

fn cert_fps_conflict(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && !a.eq_ignore_ascii_case(b)
}

fn apply_access_reply_json(json_str: &str, state: &mut AppleAppState) -> Result<(), String> {
    let reply: AccessReplyJson =
        serde_json::from_str(json_str).map_err(|e| format!("解析设备授权响应失败：{e}"))?;
    if !reply.ok {
        return Err(reply.error.unwrap_or_else(|| "主机未接受设备授权操作。".into()));
    }
    let Some(settings) = reply.settings else {
        return Ok(());
    };
    state.host_settings.password_enabled = settings.enabled;
    state.host_settings.has_password = settings.has_password;
    state.host_settings.password_hash_set = settings.has_password;
    state.host_settings.fingerprint = settings.host_fingerprint;
    if !settings.remote_code.is_empty() {
        state.host_settings.remote_code = settings.remote_code;
    }
    if !settings.temp_password.is_empty() {
        state.host_settings.temp_password = settings.temp_password;
    }
    if !settings.temp_password_rotation_mode.is_empty() {
        state.host_settings.temp_password_rotation_mode = settings.temp_password_rotation_mode;
    }
    if settings.temp_password_rotation_minutes > 0 {
        state.host_settings.temp_password_rotation_minutes = settings.temp_password_rotation_minutes;
    }

    let mut merged: Vec<AuthorizedDevice> = state
        .host_settings
        .authorized_devices
        .iter()
        .filter(|d| !d.paired_id.is_empty())
        .cloned()
        .map(|mut d| {
            d.trusted = false;
            d.kind = "paired".into();
            d.id = d.paired_id.clone();
            d.key = format!("paired:{}", d.paired_id);
            if !d.cert_fingerprint.is_empty() {
                d.fingerprint = d.cert_fingerprint.clone();
            }
            d
        })
        .collect();

    for td in settings.trusted_devices {
        if let Some(existing) = merged.iter_mut().find(|d| {
            cert_fp_matches(&d.fingerprint, &td.fingerprint)
                || cert_fp_matches(&d.cert_fingerprint, &td.cert_fingerprint)
                || cert_fp_matches(&d.fingerprint, &td.cert_fingerprint)
                || (!d.name.is_empty()
                    && d.name == td.name
                    && !cert_fps_conflict(&d.cert_fingerprint, &td.cert_fingerprint))
        }) {
            existing.trusted = true;
            existing.fingerprint = td.fingerprint;
            if !td.cert_fingerprint.is_empty() {
                existing.cert_fingerprint = td.cert_fingerprint;
            }
            if !td.name.is_empty() {
                existing.name = td.name;
            }
        } else {
            merged.push(AuthorizedDevice {
                id: td.fingerprint.clone(),
                key: format!("trusted:{}", td.fingerprint),
                kind: "trusted".into(),
                paired_id: String::new(),
                fingerprint: td.fingerprint,
                cert_fingerprint: td.cert_fingerprint,
                name: td.name,
                enabled: true,
                trusted: true,
            });
        }
    }
    state.host_settings.authorized_devices = merged;
    state.host_settings.authorized_device_count = state.host_settings.authorized_devices.len();
    Ok(())
}

fn apply_device_reply_json(json_str: &str, state: &mut AppleAppState) {
    let Ok(reply) = serde_json::from_str::<DeviceReplyJson>(json_str) else {
        return;
    };
    if !reply.ok {
        return;
    }
    let live_ids: std::collections::HashSet<&str> =
        reply.devices.iter().map(|d| d.id.as_str()).collect();
    state.host_settings.authorized_devices.retain_mut(|d| {
        if !d.paired_id.is_empty() && !live_ids.contains(d.paired_id.as_str()) {
            if d.trusted {
                d.paired_id.clear();
                d.kind = "trusted".into();
                d.id = d.fingerprint.clone();
                d.key = format!("trusted:{}", d.fingerprint);
                true
            } else {
                false
            }
        } else {
            true
        }
    });

    for dev in reply.devices {
        if let Some(existing) = state
            .host_settings
            .authorized_devices
            .iter_mut()
            .find(|d| {
                d.id == dev.id
                    || d.paired_id == dev.id
                    || cert_fp_matches(&d.cert_fingerprint, &dev.fingerprint)
                    || cert_fp_matches(&d.fingerprint, &dev.fingerprint)
                    || (!d.name.is_empty()
                        && d.name == dev.name
                        && !cert_fps_conflict(&d.cert_fingerprint, &dev.fingerprint))
            })
        {
            existing.paired_id = dev.id;
            existing.enabled = dev.enabled;
            if !dev.fingerprint.is_empty() {
                existing.cert_fingerprint = dev.fingerprint.clone();
            }
            if existing.fingerprint.is_empty() && !dev.fingerprint.is_empty() {
                existing.fingerprint = dev.fingerprint;
            }
            if existing.name.is_empty() && !dev.name.is_empty() {
                existing.name = dev.name;
            }
        } else {
            state.host_settings.authorized_devices.push(AuthorizedDevice {
                id: dev.id.clone(),
                key: format!("paired:{}", dev.id),
                kind: "paired".into(),
                paired_id: dev.id,
                fingerprint: dev.fingerprint.clone(),
                cert_fingerprint: dev.fingerprint,
                name: dev.name,
                enabled: dev.enabled,
                trusted: false,
            });
        }
    }
    state.host_settings.authorized_device_count = state.host_settings.authorized_devices.len();
}
