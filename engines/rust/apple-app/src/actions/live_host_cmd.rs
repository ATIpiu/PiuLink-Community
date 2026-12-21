use super::{AppleAppController, DispatchResult};
use crate::state::{
    default_rendezvous_servers, invite_join_url, LiveOutput, VirtualDisplayEntry,
};
use serde_json::Value;
use uuid::Uuid;

impl AppleAppController {
    pub(super) fn dispatch_live_or_host_cmd_inner(&mut self, cmd: &str, payload: &Value) -> DispatchResult {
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
                let next = match self.state.live_stream.hud_mode.as_str() {
                    "simple" => "detailed",
                    "detailed" => "off",
                    _ => if self.state.live_stream.hud { "detailed" } else { "simple" },
                };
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
}
