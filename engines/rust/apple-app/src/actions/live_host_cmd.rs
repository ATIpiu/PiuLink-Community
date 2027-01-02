use super::{AppleAppController, DispatchResult};
use crate::state::{
    default_rendezvous_servers, invite_join_url, LiveOutput, VirtualDisplayEntry,
};
use serde_json::{json, Value};
use uuid::Uuid;

impl AppleAppController {
    pub(super) fn apply_companion_session_response(&mut self, val: &Value) {
        if let Some(outputs) = val.get("outputs").and_then(Value::as_array) {
            self.state.live_stream.outputs = outputs
                .iter()
                .filter_map(|o| {
                    let key = o.get("key").and_then(Value::as_str)?.to_owned();
                    let name = o
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("显示器")
                        .to_owned();
                    Some(LiveOutput {
                        key,
                        name,
                        active: o.get("active").and_then(Value::as_bool).unwrap_or(true),
                        is_virtual: o.get("virtual").and_then(Value::as_bool).unwrap_or(false),
                        capture: o.get("capture").and_then(Value::as_bool).unwrap_or(false),
                        capture_allowed: o
                            .get("captureAllowed")
                            .and_then(Value::as_bool)
                            .unwrap_or(true),
                        remove_allowed: o
                            .get("removeAllowed")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    })
                })
                .collect();
        }
        if let Some(status) = val.get("createStatus").and_then(Value::as_str) {
            self.state.live_stream.can_create_virtual_display = matches!(status, "available" | "ready");
        }
        if let Some(vd) = val.get("virtualDesktop").and_then(Value::as_object) {
            self.state.live_stream.virtual_desktop_resizable = vd
                .get("resizeStreamAllowed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            self.state.live_stream.virtual_desktop_key = vd
                .get("key")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            if let Some(cur) = vd.get("current").and_then(Value::as_object) {
                if let Some(w) = cur.get("width").and_then(Value::as_u64) {
                    self.state.live_stream.current_width = w as u32;
                }
                if let Some(h) = cur.get("height").and_then(Value::as_u64) {
                    self.state.live_stream.current_height = h as u32;
                }
                if let Some(f) = cur.get("fps").and_then(Value::as_u64) {
                    self.state.live_stream.current_fps = f as u32;
                }
            }
        } else if val.get("virtualDesktop").is_some() {
            self.state.live_stream.virtual_desktop_resizable = false;
            self.state.live_stream.virtual_desktop_key = None;
        }
        if let Some(cd) = val.get("captureDesktop").and_then(Value::as_object) {
            if let Some(cur) = cd.get("current").and_then(Value::as_object) {
                if let Some(w) = cur.get("width").and_then(Value::as_u64) {
                    self.state.live_stream.current_width = w as u32;
                }
                if let Some(h) = cur.get("height").and_then(Value::as_u64) {
                    self.state.live_stream.current_height = h as u32;
                }
                if let Some(f) = cur.get("fps").and_then(Value::as_u64) {
                    self.state.live_stream.current_fps = f as u32;
                }
            }
        }
        if let Some(ev) = val.get("encodedVideo").and_then(Value::as_object) {
            if let Some(w) = ev.get("width").and_then(Value::as_u64) {
                self.state.live_stream.current_width = w as u32;
            }
            if let Some(h) = ev.get("height").and_then(Value::as_u64) {
                self.state.live_stream.current_height = h as u32;
            }
            if let Some(f) = ev.get("fps").and_then(Value::as_u64) {
                self.state.live_stream.current_fps = f as u32;
            }
        }
        if let Some(ss) = val
            .get("windowsSuperScreen")
            .or_else(|| val.get("superScreenActive"))
            .and_then(Value::as_bool)
        {
            self.state.live_stream.windows_super_screen = Some(ss);
        }
        if let Some(ext) = val
            .get("virtualExtensionActive")
            .or_else(|| val.get("extendedVirtual"))
            .and_then(Value::as_bool)
        {
            self.state.live_stream.virtual_extension_active = ext;
        }
    }

    pub(super) fn apply_live_mode_change(
        &mut self,
        cmd: &str,
        w: u32,
        h: u32,
        fps: Option<u32>,
    ) -> DispatchResult {
        let target_fps = fps.unwrap_or(self.state.live_stream.current_fps.max(30));
        #[cfg(target_os = "macos")]
        if let Some(rt) = self.mac_rt.as_ref() {
            let selected_dev = self.selected_device().cloned();
            let live = &self.state.live_stream;
            let key = live.virtual_desktop_key.clone().filter(|_| live.virtual_desktop_resizable)
                .or_else(|| live.outputs.iter().find(|out| out.capture).map(|out| out.key.clone()));
            let key = match key.filter(|v| !v.is_empty()) {
                Some(k) => k,
                None => {
                    let list = match rt.call_session_display(selected_dev.as_ref(), live.session_id.as_deref(), json!({"action": "list"})) {
                        Ok(value) => value,
                        Err(err) => return DispatchResult::err(cmd, err),
                    };
                    let Some(key) = list["outputs"].as_array().and_then(|outputs| outputs.iter()
                        .find(|output| output["capture"] == true))
                        .and_then(|output| output["key"].as_str()).filter(|k| !k.is_empty()) else {
                        return DispatchResult::err(cmd, "未找到正在采集的显示器，请刷新显示器列表。");
                    };
                    key.to_owned()
                }
            };
            let action_payload = json!({
                "action": if live.virtual_desktop_resizable { "resize-stream" } else { "stream-mode" },
                "key": key, "width": w, "height": h, "fps": target_fps,
            });
            let call_res = rt.call_session_display(
                selected_dev.as_ref(),
                self.state.live_stream.session_id.as_deref(),
                action_payload,
            );
            match call_res {
                Ok(resp) => {
                    self.apply_companion_session_response(&resp);
                }
                Err(err) => {
                    self.state.form_error = Some(err.clone());
                    return DispatchResult::err(cmd, err);
                }
            }
            if let Some(ref rt) = self.mac_rt {
                let _ = rt.send_live_ipc_command(json!({
                    "protocolVersion": 1,
                    "command": "setMode",
                    "width": w,
                    "height": h,
                    "fps": target_fps,
                }));
            }
        }
        self.state.live_stream.current_width = w;
        self.state.live_stream.current_height = h;
        self.state.live_stream.current_fps = target_fps;
        self.state.stream.resolution = format!("{w}x{h}");
        self.state.stream.fps = target_fps.to_string();
        #[cfg(target_os = "macos")]
        if self.mac_rt.is_some() {
            if let Err(err) = crate::mac_runtime::save_hosts_json(&self.state.devices, &self.state.stream) {
                let msg = format!("已切换串流模式，但保存配置失败：{err}");
                self.state.form_error = Some(msg.clone());
                self.state.status = msg.clone();
                return DispatchResult::err(cmd, msg);
            }
        }
        DispatchResult::ok(
            cmd,
            format!("已切换串流模式 {w}x{h}@{}。", self.state.live_stream.current_fps),
        )
    }

    fn send_live_setting(&self, command: &str, value: i32) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        if let Some(ref rt) = self.mac_rt {
            return rt.send_live_ipc_command(json!({
                "protocolVersion": 1,
                "command": command,
                "value": value,
            }));
        }
        let _ = (command, value);
        Ok(())
    }

    pub(super) fn dispatch_live_or_host_cmd_inner(&mut self, cmd: &str, payload: &Value) -> DispatchResult {
        match cmd {
            "set-auto-bitrate" => {
                self.state.live_stream.auto_bitrate = true;
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let _ = rt.send_live_ipc_command(json!({
                        "protocolVersion": 1,
                        "command": "setBitrateKbps",
                        "value": self.state.live_stream.bitrate_kbps as i32,
                    }));
                }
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
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let _ = rt.send_live_ipc_command(json!({
                        "protocolVersion": 1,
                        "command": "setBitrateKbps",
                        "value": self.state.live_stream.bitrate_kbps as i32,
                    }));
                }
                DispatchResult::ok(cmd, format!("已设置固定码率 {} kbps。", self.state.live_stream.bitrate_kbps))
            }
            "toggle-view-only" => {
                let next = payload
                    .get("flag")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.state.live_stream.view_only);
                if let Err(err) = self.send_live_setting("setViewOnly", i32::from(next)) {
                    return DispatchResult::err(cmd, err);
                }
                self.state.live_stream.view_only = next;
                DispatchResult::ok(
                    cmd,
                    if next { "已开启只看模式（锁定输入）。" } else { "已关闭只看模式（恢复控制）。" },
                )
            }
            "send-shortcut" => {
                let preset = payload
                    .get("shortcut")
                    .or_else(|| payload.get("val"))
                    .or_else(|| payload.get("value"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let (modifiers, keycode) = if let (Some(m), Some(k)) = (
                    payload.get("modifiers").and_then(Value::as_i64),
                    payload.get("keycode").and_then(Value::as_i64),
                ) {
                    (m as i32, k as i32)
                } else if let Some(key_str) = payload.get("keycode").and_then(Value::as_str) {
                    let mut mod_mask: i32 = 0;
                    if let Some(arr) = payload.get("modifiers").and_then(Value::as_array) {
                        for m in arr.iter().filter_map(Value::as_str) {
                            match m.to_ascii_lowercase().as_str() {
                                "shift" => mod_mask |= 0x01,
                                "ctrl" | "control" => mod_mask |= 0x02,
                                "alt" | "option" => mod_mask |= 0x04,
                                "meta" | "win" | "cmd" | "super" => mod_mask |= 0x08,
                                _ => {}
                            }
                        }
                    }
                    let vk: Option<i32> = match key_str {
                        k if k.len() == 4 && k.starts_with("Key") => {
                            let b = k.as_bytes()[3].to_ascii_uppercase();
                            b.is_ascii_uppercase().then_some(b as i32)
                        }
                        k if k.len() == 6 && k.starts_with("Digit") => {
                            let b = k.as_bytes()[5];
                            b.is_ascii_digit().then_some(b as i32)
                        }
                        k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => {
                            Some(k.as_bytes()[0].to_ascii_uppercase() as i32)
                        }
                        "Delete" => Some(0x2E),
                        "Tab" => Some(0x09),
                        "Escape" => Some(0x1B),
                        "Enter" => Some(0x0D),
                        "Space" => Some(0x20),
                        "Backspace" => Some(0x08),
                        "PrintScreen" => Some(0x2C),
                        "ArrowLeft" => Some(0x25),
                        "ArrowUp" => Some(0x26),
                        "ArrowRight" => Some(0x27),
                        "ArrowDown" => Some(0x28),
                        k if k.starts_with('F') => k[1..]
                            .parse::<i32>()
                            .ok()
                            .filter(|n| (1..=12).contains(n))
                            .map(|n| 0x6F + n),
                        _ => None,
                    };
                    let Some(vk) = vk else {
                        return DispatchResult::err(cmd, "未知的快捷键组合。");
                    };
                    (mod_mask, vk)
                } else {
                    match preset.to_ascii_lowercase().as_str() {
                        "ctrl-alt-del" | "cad" => (0x02 | 0x04, 0x2E), // MODIFIER_CTRL | MODIFIER_ALT + VK_DELETE
                        "win-d" | "desktop" => (0x08, 0x44),           // MODIFIER_META + 'D'
                        "alt-tab" => (0x04, 0x09),                     // MODIFIER_ALT + VK_TAB
                        "task-manager" | "ctrl-shift-esc" => (0x02 | 0x01, 0x1B), // CTRL | SHIFT + VK_ESCAPE
                        _ => return DispatchResult::err(cmd, "未知的快捷键组合。"),
                    }
                };
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.send_live_ipc_command(json!({
                        "protocolVersion": 1,
                        "command": "sendShortcut",
                        "modifiers": modifiers,
                        "keycode": keycode,
                    })) {
                        return DispatchResult::err(cmd, err);
                    }
                }
                DispatchResult::ok(cmd, "已向远程主机发送快捷键。")
            }
            "refresh-session-displays" | "live-status" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let selected_dev = self.selected_device().cloned();
                    let resp = rt.call_session_display(
                        selected_dev.as_ref(),
                        self.state.live_stream.session_id.as_deref(),
                        json!({ "action": "list" }),
                    );
                    match resp {
                        Ok(val) => {
                            self.apply_companion_session_response(&val);
                            return DispatchResult::ok(cmd, "已刷新会话显示器状态。");
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                }
                DispatchResult::ok(cmd, "已刷新会话显示器状态。")
            }
            "toggle-mute" => {
                let next = payload.get("flag").and_then(Value::as_bool)
                    .unwrap_or(!self.state.live_stream.muted);
                if let Err(err) = self.send_live_setting("setMuted", i32::from(next)) {
                    return DispatchResult::err(cmd, err);
                }
                self.state.live_stream.muted = next;
                DispatchResult::ok(cmd, "已切换静音状态。")
            }
            "toggle-mic" => {
                if !self.state.live_stream.active {
                    self.state.live_stream.mic_state = "off".into();
                    return DispatchResult::err(cmd, "请先连接远程主机后再开启麦克风回传。");
                }
                let turning_off = matches!(
                    self.state.live_stream.mic_state.as_str(),
                    "on" | "starting"
                );
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.toggle_live_mic() {
                        self.state.live_stream.mic_state = "off".into();
                        return DispatchResult::err(cmd, err);
                    }
                    self.state.live_stream.mic_state =
                        if turning_off { "stopping" } else { "starting" }.into();
                    return DispatchResult::ok(
                        cmd,
                        if turning_off {
                            "正在关闭麦克风回传…"
                        } else {
                            "正在开启麦克风回传…"
                        },
                    );
                }
                self.state.live_stream.mic_state = if turning_off { "off" } else { "on" }.into();
                DispatchResult::ok(
                    cmd,
                    if turning_off {
                        "已关闭麦克风回传。"
                    } else {
                        "已开启麦克风回传。"
                    },
                )
            }
            "toggle-cursor" => {
                let next = payload.get("flag").and_then(Value::as_bool)
                    .unwrap_or(!self.state.live_stream.local_cursor);
                if let Err(err) = self.send_live_setting("setLocalCursor", i32::from(next)) {
                    return DispatchResult::err(cmd, err);
                }
                self.state.live_stream.local_cursor = next;
                DispatchResult::ok(cmd, "已切换本地鼠标显示。")
            }
            "toggle-hud" => {
                let (next, code) = match payload.get("value").and_then(Value::as_str) {
                    Some("off") => ("off", 0),
                    Some("simple") => ("simple", 1),
                    Some("detailed") => ("detailed", 2),
                    Some(_) => return DispatchResult::err(cmd, "无法识别的性能浮层模式。"),
                    None => match self.state.live_stream.hud_mode.as_str() {
                        "simple" => ("detailed", 2),
                        "detailed" => ("off", 0),
                        _ => ("simple", 1),
                    },
                };
                if let Err(err) = self.send_live_setting("setHud", code) {
                    return DispatchResult::err(cmd, err);
                }
                self.state.live_stream.hud_mode = next.to_string();
                self.state.live_stream.hud = next != "off";
                let msg = match next {
                    "simple" => "性能 HUD · 简单",
                    "detailed" => "性能 HUD · 高级（自动记录串流日志）",
                    _ => "性能 HUD · 已关闭",
                };
                DispatchResult::ok(cmd, msg)
            }
            "toggle-compact" => {
                let next = payload.get("flag").and_then(Value::as_bool)
                    .unwrap_or(!self.state.live_stream.compact);
                if let Err(err) = self.send_live_setting("setCompact", i32::from(next)) {
                    return DispatchResult::err(cmd, err);
                }
                self.state.live_stream.compact = next;
                DispatchResult::ok(cmd, "已切换小窗模式。")
            }
            "toggle-fullscreen" => {
                let next = payload.get("flag").and_then(Value::as_bool)
                    .unwrap_or(!self.state.live_stream.fullscreen);
                if let Err(err) = self.send_live_setting("setFullscreen", i32::from(next)) {
                    return DispatchResult::err(cmd, err);
                }
                self.state.live_stream.fullscreen = next;
                DispatchResult::ok(cmd, "已切换全屏模式。")
            }
            "toggle-super-screen" => {
                let next = payload
                    .get("flag")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.state.live_stream.windows_super_screen.unwrap_or(false));
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let selected_dev = self.selected_device().cloned();
                    let action_name = if next { "enter-super-screen" } else { "exit-super-screen" };
                    match rt.call_session_display(
                        selected_dev.as_ref(),
                        self.state.live_stream.session_id.as_deref(),
                        json!({ "action": action_name }),
                    ) {
                        Ok(val) => {
                            self.apply_companion_session_response(&val);
                            self.state.live_stream.windows_super_screen = Some(next);
                            return DispatchResult::ok(
                                cmd,
                                if next { "已进入超级屏幕。" } else { "已退出超级屏幕。" },
                            );
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                }
                self.state.live_stream.windows_super_screen = Some(next);
                DispatchResult::ok(cmd, "已切换超级屏幕状态。")
            }
            "extend-virtual" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let selected_dev = self.selected_device().cloned();
                    match rt.call_session_display(
                        selected_dev.as_ref(),
                        self.state.live_stream.session_id.as_deref(),
                        json!({ "action": "extend-virtual" }),
                    ) {
                        Ok(val) => {
                            self.apply_companion_session_response(&val);
                            self.state.live_stream.virtual_extension_active = true;
                            return DispatchResult::ok(cmd, "已开启虚拟扩展屏。");
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                }
                self.state.live_stream.virtual_extension_active = true;
                DispatchResult::ok(cmd, "已开启虚拟扩展屏。")
            }
            "close-virtual-extension" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let selected_dev = self.selected_device().cloned();
                    match rt.call_session_display(
                        selected_dev.as_ref(),
                        self.state.live_stream.session_id.as_deref(),
                        json!({ "action": "close-virtual-extension" }),
                    ) {
                        Ok(val) => {
                            self.apply_companion_session_response(&val);
                            self.state.live_stream.virtual_extension_active = false;
                            return DispatchResult::ok(cmd, "已关闭虚拟扩展屏。");
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                }
                self.state.live_stream.virtual_extension_active = false;
                DispatchResult::ok(cmd, "已关闭虚拟扩展屏。")
            }
            "capture-output" => {
                let key = payload
                    .get("val")
                    .or_else(|| payload.get("value"))
                    .or_else(|| payload.get("key"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                #[cfg(target_os = "macos")]
                if let Some(rt) = self.mac_rt.as_ref() {
                    let selected_dev = self.selected_device().cloned();
                    let call_res = rt.call_session_display(
                        selected_dev.as_ref(),
                        self.state.live_stream.session_id.as_deref(),
                        json!({ "action": "capture", "key": key }),
                    );
                    match call_res {
                        Ok(val) => {
                            self.apply_companion_session_response(&val);
                            if let Some(idx) = self
                                .state
                                .live_stream
                                .outputs
                                .iter()
                                .position(|o| o.key == key)
                            {
                                if let Some(ref rt) = self.mac_rt {
                                    let _ = rt.send_live_ipc_command(json!({
                                        "protocolVersion": 1,
                                        "command": "setDisplay",
                                        "value": idx as i32,
                                    }));
                                }
                            }
                            return DispatchResult::ok(cmd, "已切换采集屏幕。");
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                }
                for o in &mut self.state.live_stream.outputs {
                    o.capture = o.key == key;
                }
                DispatchResult::ok(cmd, "已切换采集屏幕。")
            }
            "refresh-vdd" => {
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    match rt.list_host_virtual_displays(&mut self.state) {
                        Ok(list) => {
                            return DispatchResult::ok(
                                cmd,
                                format!("已刷新虚拟显示器列表（共 {} 个）。", list.len()),
                            );
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                }
                DispatchResult::ok(cmd, "已刷新虚拟显示器列表。")
            }
            "create-vdd" => {
                let w = payload.get("width").and_then(Value::as_u64).unwrap_or(1920) as u32;
                let h = payload.get("height").and_then(Value::as_u64).unwrap_or(1080) as u32;
                let fps_u64 = payload.get("fps").and_then(Value::as_u64).unwrap_or(144);
                let Ok(fps) = u32::try_from(fps_u64) else {
                    return DispatchResult::err(cmd, "虚拟显示器刷新率必须在 24–240 Hz 之间。");
                };
                if !(24..=240).contains(&fps) {
                    return DispatchResult::err(cmd, "虚拟显示器刷新率必须在 24–240 Hz 之间。");
                }
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    match rt.create_host_virtual_display(w, h, fps, &mut self.state) {
                        Ok(_) => {
                            return DispatchResult::ok(
                                cmd,
                                format!("已创建虚拟屏幕 ({w}×{h}@{fps}Hz)。"),
                            );
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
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
                    width: w,
                    height: h,
                    fps,
                });
                DispatchResult::ok(cmd, format!("已创建虚拟屏幕 #{next_id} ({fps}Hz)。"))
            }
            "create-virtual" => {
                let fps_u64 = payload.get("fps").and_then(Value::as_u64).unwrap_or(144);
                let Ok(fps) = u32::try_from(fps_u64) else {
                    return DispatchResult::err(cmd, "虚拟显示器刷新率必须在 24–240 Hz 之间。");
                };
                if !(24..=240).contains(&fps) {
                    return DispatchResult::err(cmd, "虚拟显示器刷新率必须在 24–240 Hz 之间。");
                }
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let selected_dev = self.selected_device().cloned();
                    let expected_count = self
                        .state
                        .live_stream
                        .outputs
                        .iter()
                        .filter(|o| o.is_virtual)
                        .count();
                    match rt.call_session_display(
                        selected_dev.as_ref(),
                        self.state.live_stream.session_id.as_deref(),
                        json!({
                            "action": "create",
                            "expectedCount": expected_count,
                        }),
                    ) {
                        Ok(val) => {
                            self.apply_companion_session_response(&val);
                            return DispatchResult::ok(cmd, "已在远程主机创建虚拟屏幕。");
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                }
                let next_id = self
                    .state
                    .host_settings
                    .virtual_displays
                    .iter()
                    .map(|v| v.id)
                    .max()
                    .map_or(10, |m| m.saturating_add(1));
                self.state
                    .host_settings
                    .virtual_displays
                    .push(VirtualDisplayEntry {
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
            "remove-vdd" => {
                let key = payload
                    .get("val")
                    .or_else(|| payload.get("value"))
                    .or_else(|| payload.get("id"))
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
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let Some(disp_id) = id_opt else {
                        return DispatchResult::err(cmd, "无效的虚拟显示器 ID。");
                    };
                    match rt.remove_host_virtual_display(disp_id, &mut self.state) {
                        Ok(_) => return DispatchResult::ok(cmd, "已移除虚拟屏幕。"),
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                }
                if let Some(id_num) = id_opt {
                    self.state
                        .host_settings
                        .virtual_displays
                        .retain(|v| v.id != id_num);
                    let hex_key = format!("{id_num:064x}");
                    self.state
                        .live_stream
                        .outputs
                        .retain(|o| o.key != key && o.key != hex_key);
                } else if !key.is_empty() {
                    self.state.live_stream.outputs.retain(|o| o.key != key);
                }
                DispatchResult::ok(cmd, "已移除虚拟屏幕。")
            }
            "remove-virtual" => {
                let key = payload
                    .get("val")
                    .or_else(|| payload.get("value"))
                    .or_else(|| payload.get("key"))
                    .and_then(|v| {
                        v.as_str()
                            .map(str::to_owned)
                            .or_else(|| v.as_u64().map(|n| n.to_string()))
                    })
                    .unwrap_or_default();
                let key = key.trim();
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    let selected_dev = self.selected_device().cloned();
                    match rt.call_session_display(
                        selected_dev.as_ref(),
                        self.state.live_stream.session_id.as_deref(),
                        json!({ "action": "disable", "key": key }),
                    ) {
                        Ok(val) => {
                            self.apply_companion_session_response(&val);
                            return DispatchResult::ok(cmd, "已移除远程虚拟屏幕。");
                        }
                        Err(err) => {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                }
                let id_opt = key.parse::<u32>().ok().or_else(|| {
                    let trimmed_hex = key.trim_start_matches('0');
                    if key.len() == 64 && !trimmed_hex.is_empty() {
                        u32::from_str_radix(trimmed_hex, 16).ok()
                    } else {
                        None
                    }
                });
                if let Some(id_num) = id_opt {
                    self.state
                        .host_settings
                        .virtual_displays
                        .retain(|v| v.id != id_num);
                    let hex_key = format!("{id_num:064x}");
                    self.state
                        .live_stream
                        .outputs
                        .retain(|o| o.key != key && o.key != hex_key);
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
                self.state.live_stream.mic_state = "off".into();
                self.state.live_stream.mic_detail.clear();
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
                if !self.state.host_settings.has_password {
                    let msg = "未设置主机连接密码，请先在「安全」页设置连接密码后自动开启 P2P 跨网直连。";
                    self.state.host_settings.allow_public_direct = false;
                    self.state.host_settings.public_direct = false;
                    self.state.host_settings.invite_enabled = false;
                    self.state.form_error = Some(msg.into());
                    self.state.toast = Some(msg.into());
                    return DispatchResult::err(cmd, msg);
                }
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    if !self.state.host_settings.invite_enabled {
                        if let Err(err) = rt.create_invite(&mut self.state) {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                    self.state.host_settings.allow_public_direct = true;
                    self.state.host_settings.public_direct = true;
                    return DispatchResult::ok(cmd, "P2P 跨网直连默认保持开启。");
                }
                self.state.host_settings.allow_public_direct = true;
                self.state.host_settings.public_direct = true;
                self.state.host_settings.invite_enabled = true;
                if self.state.host_settings.invite_link.is_none() {
                    let primary = self.state.primary_rendezvous_server();
                    self.state.host_settings.invite_link =
                        Some(invite_join_url(&primary, &Uuid::new_v4().to_string()));
                }
                DispatchResult::ok(cmd, "P2P 跨网直连默认保持开启。")
            }
            "toggle-session-guardian" => {
                let next = payload
                    .get("flag")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.state.host_settings.session_guardian);
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.set_session_guardian(next) {
                        let msg = format!("切换会话守护失败：{err}");
                        self.state.form_error = Some(msg.clone());
                        return DispatchResult::err(cmd, msg);
                    }
                }
                self.state.host_settings.session_guardian = next;
                DispatchResult::ok(cmd, "已切换会话守护。")
            }
            "toggle-openssh" => {
                let mut res = DispatchResult::ok(cmd, "请在 macOS 共享设置中管理远程登录。");
                res.external_url = Some("x-apple.systempreferences:com.apple.Sharing-Settings.extension".into());
                res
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
                let next_enabled = self
                    .state
                    .host_settings
                    .authorized_devices
                    .iter()
                    .find(|d| {
                        (!d.id.is_empty() && d.id == clean)
                            || (!d.paired_id.is_empty() && d.paired_id == clean)
                            || (!d.key.is_empty() && d.key == raw)
                    })
                    .map(|d| payload.get("flag").and_then(Value::as_bool).unwrap_or(!d.enabled))
                    .unwrap_or_else(|| payload.get("flag").and_then(Value::as_bool).unwrap_or(true));
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = rt.set_device_enabled(clean, next_enabled) {
                        let msg = format!("切换设备状态失败：{err}");
                        self.state.form_error = Some(msg.clone());
                        return DispatchResult::err(cmd, msg);
                    }
                }
                if let Some(d) = self.state.host_settings.authorized_devices.iter_mut().find(|d| {
                    (!d.id.is_empty() && d.id == clean)
                        || (!d.paired_id.is_empty() && d.paired_id == clean)
                        || (!d.key.is_empty() && d.key == raw)
                }) {
                    d.enabled = next_enabled;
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
                    if let Err(err) = rt.unpair_device(clean) {
                        let msg = format!("移除设备失败：{err}");
                        self.state.form_error = Some(msg.clone());
                        return DispatchResult::err(cmd, msg);
                    }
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
                    if let Some(ref mut rt) = self.mac_rt {
                        let was_running = self.state.host_settings.running;
                        if was_running {
                            rt.stop_host();
                            self.state.host_settings.running = false;
                        }
                        if let Err(err) = crate::mac_runtime::write_host_port(
                            &crate::mac_runtime::host_profile_dir(),
                            None,
                        ) {
                            self.state.form_error = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                        let name = self.state.machine_name.clone();
                        if rt.start_host(48989, &name).is_ok() {
                            self.state.host_settings.running = true;
                            self.state.host_summary.error = None;
                            rt.restore_host_access_and_p2p(&mut self.state);
                        }
                    }
                    self.state.host_settings.custom_port_enabled = false;
                    self.state.host_settings.custom_port = None;
                    self.state.host_settings.port = 48989;
                    return DispatchResult::ok(cmd, "已恢复默认主机端口 48989 并重启被控服务。");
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
                        return DispatchResult::err(cmd, err);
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
                DispatchResult::ok(cmd, format!("已应用主机端口 {port} 并重启被控服务。"))
            }
            "set-password" => {
                let flag = payload.get("flag").and_then(Value::as_bool);
                let enabled = flag.unwrap_or(true);
                let pwd = payload
                    .get("password")
                    .or_else(|| payload.get("value"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let mut next_hash_set = self.state.host_settings.password_hash_set;
                if enabled && !(flag == Some(true) && pwd.is_empty() && next_hash_set) {
                    if !Self::valid_host_password(pwd) {
                        let msg = "连接密码需为 8–128 位有效字符，且不能全为空白或包含控制字符。";
                        self.state.form_error = Some(msg.into());
                        return DispatchResult::err(cmd, msg);
                    }
                    next_hash_set = true;
                } else if !pwd.is_empty() {
                    if !Self::valid_host_password(pwd) {
                        let msg = "连接密码需为 8–128 位有效字符，且不能全为空白或包含控制字符。";
                        self.state.form_error = Some(msg.into());
                        return DispatchResult::err(cmd, msg);
                    }
                    next_hash_set = true;
                }
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    let pwd_opt = if pwd.is_empty() { None } else { Some(pwd) };
                    if let Err(err) = rt.save_device_access(enabled, pwd_opt, &mut self.state) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(cmd, err);
                    }
                    if self.state.host_settings.has_password {
                        if self.state.host_settings.running && !self.state.host_settings.invite_enabled {
                            let _ = rt.create_invite(&mut self.state);
                        }
                        self.state.host_settings.allow_public_direct = true;
                        self.state.host_settings.public_direct = true;
                    }
                }
                self.state.host_settings.password_hash_set = next_hash_set;
                self.state.host_settings.password_enabled = enabled;
                self.state.host_settings.has_password =
                    self.state.host_settings.password_enabled && self.state.host_settings.password_hash_set;
                if self.state.host_settings.has_password {
                    self.state.host_settings.allow_public_direct = true;
                    self.state.host_settings.public_direct = true;
                    self.state.host_settings.invite_enabled = true;
                }
                DispatchResult::ok(cmd, "已更新主机连接密码设置。")
            }
            "set-mode" | "select-mode" => {
                let spec = payload
                    .get("mode")
                    .or_else(|| payload.get("value"))
                    .or_else(|| payload.get("val"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let Some((w, h, fps)) = Self::parse_live_mode(spec) else {
                    self.state.form_error = Some("画面分辨率或帧率格式无效。".into());
                    return DispatchResult::err(cmd, "画面分辨率或帧率格式无效。");
                };
                self.apply_live_mode_change(cmd, w, h, fps)
            }
            "transfer-roots" | "transfer-list" | "transfer-download" | "transfer-upload" => {
                self.dispatch_mac_action(cmd, payload)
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
                #[cfg(target_os = "macos")]
                if let Some(ref rt) = self.mac_rt {
                    if let Err(err) = crate::mac_runtime::write_host_super_screen_isolate(
                        &crate::mac_runtime::host_profile_dir(),
                        next,
                    ) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(cmd, err);
                    }
                    if self.state.host_settings.running {
                        match rt.set_super_screen_isolate(next) {
                            Ok(applied) => {
                                self.state.host_settings.super_screen_isolate = applied;
                                self.state.toast = Some(
                                    if applied {
                                        "已开启超级屏隔离"
                                    } else {
                                        "已关闭超级屏隔离"
                                    }
                                    .into(),
                                );
                                return DispatchResult::ok(cmd, "已切换超级屏隔离。");
                            }
                            Err(err) => {
                                self.state.form_error = Some(err.clone());
                                self.state.toast = Some(err.clone());
                                return DispatchResult::err(cmd, err);
                            }
                        }
                    }
                }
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
                let msg = if next {
                    "已记录静态 10Hz 降帧偏好（仅当前会话，暂未持久化到 macOS 主机引擎）。"
                } else {
                    "已关闭静态 10Hz 降帧偏好（仅当前会话）。"
                };
                self.state.toast = Some(msg.into());
                DispatchResult::ok(cmd, msg)
            }
            "toggle-unlock-agent" => {
                let next = payload
                    .get("flag")
                    .and_then(Value::as_bool)
                    .unwrap_or(!self.state.host_settings.unlock_agent_enabled);
                self.state.host_settings.unlock_agent_enabled = next;
                let msg = if next {
                    "已记录锁屏无感唤醒代理偏好（仅当前会话，暂未持久化）。"
                } else {
                    "已关闭锁屏无感唤醒代理偏好（仅当前会话）。"
                };
                self.state.toast = Some(msg.into());
                DispatchResult::ok(cmd, msg)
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
                let msg = format!("已记录编码器偏好 {enc}（仅当前会话，macOS 主机后端暂未支持热切换或持久化）。");
                self.state.toast = Some(msg.clone());
                DispatchResult::ok(cmd, msg)
            }
            "set-audio-route" => {
                let route = payload
                    .get("value")
                    .or_else(|| payload.get("val"))
                    .and_then(Value::as_str)
                    .unwrap_or("auto-surround");
                self.state.host_settings.audio_route = route.to_owned();
                let msg = format!("已记录音频路由偏好 {route}（仅当前会话，暂未持久化）。");
                self.state.toast = Some(msg.clone());
                DispatchResult::ok(cmd, msg)
            }
            "set-audio-sink" => {
                let raw = payload
                    .get("value")
                    .or_else(|| payload.get("val"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let normalized = if raw.is_empty() || raw.eq_ignore_ascii_case("default") {
                    String::new()
                } else {
                    raw.to_owned()
                };
                #[cfg(target_os = "macos")]
                if self.mac_rt.is_some() {
                    if let Err(err) = crate::mac_runtime::write_host_audio_sink(
                        &crate::mac_runtime::host_profile_dir(),
                        (!normalized.is_empty()).then_some(normalized.as_str()),
                    ) {
                        self.state.form_error = Some(err.clone());
                        return DispatchResult::err(cmd, err);
                    }
                }
                self.state.host_settings.audio_sink = normalized.clone();
                let msg = if normalized.is_empty() {
                    "已恢复默认主机音频输出设备（重启主机后生效）。".to_owned()
                } else {
                    format!("已设置主机音频输出设备为 {normalized}（重启主机后生效）。")
                };
                self.state.toast = Some(msg.clone());
                DispatchResult::ok(cmd, msg)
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
            "poll-missing-permissions" => {
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    rt.poll_missing_permissions(&mut self.state);
                }
                DispatchResult::ok(cmd, "已轮询待授权的系统权限。")
            }
            "open-console" => {
                let https_port = self.state.host_settings.port.saturating_sub(5);
                let url = format!("https://127.0.0.1:{https_port}/");
                self.state.last_external_url = Some(url.clone());
                let mut res = DispatchResult::ok(cmd, "已打开本机控制台。");
                res.external_url = Some(url);
                res
            }
            "open-blackhole-download" => {
                let url = "https://existential.audio/blackhole/";
                self.state.last_external_url = Some(url.into());
                let mut res = DispatchResult::ok(
                    cmd,
                    "已打开 BlackHole 2ch 虚拟音频驱动下载页（亦可在终端执行 brew install blackhole-2ch）。",
                );
                res.external_url = Some(url.into());
                res
            }
            "open-vbcable-download" => {
                let url = "https://vb-audio.com/Cable/";
                self.state.last_external_url = Some(url.into());
                let mut res = DispatchResult::ok(
                    cmd,
                    "已打开 VB-Cable 虚拟麦克风/扬声器驱动下载页。",
                );
                res.external_url = Some(url.into());
                res
            }
            "open-sound-settings" => {
                let url = "x-apple.systempreferences:com.apple.Sound-Settings.extension";
                self.state.last_external_url = Some(url.into());
                let mut res = DispatchResult::ok(cmd, "已打开 macOS 声音设置。");
                res.external_url = Some(url.into());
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
                    "已将 PiuLink 加入「录屏与系统录音」列表并打开系统设置，请直接开启 PiuLink 右侧开关（授权后点「退出并重新打开」立即生效）。",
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
                        let mut res = DispatchResult::ok(cmd, "远程键鼠控制权限已授权。");
                        res.permission_guide = Some("close".into());
                        self.state.toast = Some("远程键鼠控制权限已授权。".into());
                        return res;
                    }
                }
                let url = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";
                self.state.last_external_url = Some(url.into());
                let msg = if self.state.host_settings.macos_protection_override_ui {
                    "已打开「系统与 App 保护覆盖」：点左下角「＋」→「最近请求 → PiuLink」→ 点「覆盖系统保护」→ 逐项点完 5 个「好」后点「允许系统与 App 保护覆盖」。"
                } else {
                    "已将 PiuLink 加入「辅助功能」列表并打开系统设置，请直接开启 PiuLink 右侧开关并输入 Mac 密码。"
                };
                let mut res = DispatchResult::ok(cmd, msg);
                res.external_url = Some(url.into());
                res.permission_guide = Some("accessibility".into());
                res
            }
            "reset-tcc-permissions" => {
                #[cfg(target_os = "macos")]
                if let Some(ref mut rt) = self.mac_rt {
                    match rt.reset_tcc_permissions(&mut self.state) {
                        Ok(msg) => {
                            let url = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
                            self.state.last_external_url = Some(url.into());
                            self.state.toast = Some(msg.clone());
                            let mut res = DispatchResult::ok(cmd, msg);
                            res.external_url = Some(url.into());
                            res.permission_guide = Some("screen".into());
                            return res;
                        }
                        Err(err) => {
                            self.state.toast = Some(err.clone());
                            return DispatchResult::err(cmd, err);
                        }
                    }
                }
                DispatchResult::err(cmd, "当前环境不支持重置 macOS TCC 权限。")
            }
            "open-local-network-settings" => {
                let url = "x-apple.systempreferences:com.apple.preference.security?Privacy_LocalNetwork";
                self.state.last_external_url = Some(url.into());
                let mut res = DispatchResult::ok(
                    cmd,
                    "已打开 macOS 本地网络权限设置，请确认 PiuLink 开关已开启。",
                );
                res.external_url = Some(url.into());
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
}
