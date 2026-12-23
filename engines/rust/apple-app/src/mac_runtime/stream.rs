use super::discovery::{extract_host_from_target, format_host_port, is_self_host_address};
use super::host_ipc::append_disk_log;
use super::paths::{app_support_dir, file_inbox_dir};
use super::MacRuntime;
use crate::client_companion::{
    self, call_companion_session_display, companion_transfer_download, companion_transfer_list,
    companion_transfer_roots, companion_transfer_upload, fetch_applist_via_stream,
    fetch_companion_displays, request_companion_lease, sync_companion_clipboard,
    CompanionDisplayItem, LiveStreamIpc,
};
use crate::state::{DeviceEntry, LiveTelemetry, StreamSettingsState};
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use uuid::Uuid;

pub struct AccessAuthOutcome {
    pub status: String,
    pub launch_permit: Option<String>,
    pub host_fingerprint: String,
}

fn selected_raw_target(device: &DeviceEntry) -> &str {
    device
        .preferred_route_id
        .as_deref()
        .and_then(|rid| device.routes.iter().find(|r| r.id == rid))
        .map(|r| r.address.as_str())
        .or_else(|| {
            device
                .routes
                .iter()
                .find(|r| r.active)
                .map(|r| r.address.as_str())
        })
        .unwrap_or(device.address.as_str())
        .trim()
}

impl MacRuntime {
    fn stop_stream_processes_only(&mut self) {
        self.clipboard_cancel.store(true, Ordering::Release);
        if let Some(ref ipc) = self.live_ipc {
            let _ = ipc.send_command(&json!({ "protocolVersion": 1, "command": "stop" }));
        }
        if let Some(mut ipc) = self.live_ipc.take() {
            ipc.stop();
        }
        if let Some(mut p2p) = self.p2p_client_child.take() {
            let _ = p2p.kill();
            let _ = p2p.wait();
        }
        if let Some(mut child) = self.stream_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        g.live_session_id = None;
        g.live_telemetry = None;
        g.active_stream_host = None;
        g.active_stream_app = None;
    }

    fn resolve_device_endpoint(
        &self,
        device: &DeviceEntry,
        configured_servers: Option<&[String]>,
    ) -> Result<String, String> {
        let raw_target = selected_raw_target(device);
        if raw_target.is_empty() {
            return Err("设备地址为空。".into());
        }
        if raw_target.starts_with("https://") || raw_target.starts_with("http://") {
            let loaded;
            let servers: &[String] = match configured_servers {
                Some(s) => s,
                None => {
                    loaded = super::persistence::load_rendezvous_servers();
                    &loaded
                }
            };
            client_companion::redeem_invite_endpoint(
                raw_target,
                servers,
                self.paths.direct_bin.as_deref(),
                Some(&self.paths.stream_bin),
            )
        } else {
            if is_self_host_address(raw_target) {
                return Err("不能连接本机作为远程主机。".into());
            }
            Ok(raw_target.to_owned())
        }
    }

    pub fn send_host_files(&mut self, path_str: &str, is_dir: bool) -> Result<String, String> {
        let src = Path::new(path_str);
        if !src.exists() {
            return Err(format!("路径不存在：{}", src.display()));
        }
        let peers_json = self.send_ipc("File peers reply ", |id| format!("file-peers {id}"))?;
        let peers_val: Value = serde_json::from_str(&peers_json)
            .map_err(|e| format!("解析收件设备列表失败：{e}"))?;
        let peer_id = peers_val
            .get("peers")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find(|p| p.get("transferReady").and_then(Value::as_bool) == Some(true))
                    .and_then(|p| p.get("id").and_then(Value::as_str))
            })
            .ok_or_else(|| "当前没有已就绪的收件设备（请先在手机/另一端连接本机）。".to_owned())?
            .to_owned();

        let send_path = if is_dir {
            if !self.paths.directory_transfer_bin.exists() {
                return Err("未找到 PiuLinkDirectoryTransfer 打包组件。".into());
            }
            let tmp_tar = std::env::temp_dir().join(format!("piulink-dir-{}.tar", Uuid::new_v4().simple()));
            let out = Command::new(&self.paths.directory_transfer_bin)
                .arg("pack")
                .arg(src)
                .arg(&tmp_tar)
                .output()
                .map_err(|e| format!("打包目录失败：{e}"))?;
            if !out.status.success() {
                return Err("目录打包失败，请检查权限或路径。".into());
            }
            tmp_tar.display().to_string()
        } else {
            src.display().to_string()
        };

        let body = json!({ "peerId": peer_id, "path": send_path }).to_string();
        let _ = self.send_ipc("File send reply ", |id| format!("file-send {id} {body}"));
        Ok(format!("已发起发送：{}", src.file_name().and_then(|n| n.to_str()).unwrap_or(path_str)))
    }

    pub fn probe_companion_fingerprint(&self, host: &str, companion_port: u16) -> Result<String, String> {
        let addr = format!("{host}:{companion_port}")
            .to_socket_addrs()
            .ok()
            .and_then(|mut it| it.next())
            .ok_or_else(|| format!("无法解析伴随端口地址 {host}:{companion_port}"))?;
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
            .map_err(|e| format!("连接伴随端口 {companion_port} 失败：{e}"))?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        stream
            .write_all(&[0x02])
            .map_err(|e| format!("写入伴随握手字节失败：{e}"))?;
        let mut buf = [0u8; 64];
        stream
            .read_exact(&mut buf)
            .map_err(|e| format!("读取伴随主机指纹失败：{e}"))?;
        Ok(String::from_utf8_lossy(&buf).to_string())
    }

    pub fn check_updates(&self, installed: &str) -> Result<String, String> {
        let (ver, _name) = self.check_updates_json(installed)?;
        if ver != installed {
            return Ok(format!("发现新版本 {ver}（当前 {installed}）。"));
        }
        Ok(format!("当前已是最新版本（{installed}）。"))
    }

    pub fn check_updates_json(&self, installed: &str) -> Result<(String, String), String> {
        let Some(ref bin) = self.paths.direct_bin else {
            return Err("未找到更新组件 piulink-direct。".into());
        };
        let channel = if cfg!(target_arch = "aarch64") { "mac-arm64" } else { "mac-x64" };
        let out = Command::new(bin)
            .args(["update", "check", channel, installed])
            .output()
            .map_err(|e| format!("执行更新检查失败：{e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() {
            return Err(format!("检查更新返回退出码 {}", out.status));
        }
        let val: Value = serde_json::from_str(stdout.trim())
            .map_err(|e| format!("解析更新响应失败：{e}"))?;
        let ver = val.get("version").and_then(Value::as_str).unwrap_or(installed).to_owned();
        let name = val.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
        Ok((ver, name))
    }

    pub fn prepare_update(&self, installed: &str, version: &str, sha256: &str) -> Result<String, String> {
        let Some(ref bin) = self.paths.direct_bin else {
            return Err("未找到更新组件 piulink-direct。".into());
        };
        let channel = if cfg!(target_arch = "aarch64") { "mac-arm64" } else { "mac-x64" };
        let cache = app_support_dir().join("Updates");
        let _ = fs::create_dir_all(&cache);
        let out = Command::new(bin)
            .args([
                "update",
                "prepare-confirmed",
                channel,
                installed,
                &cache.display().to_string(),
                "",
                version,
                sha256,
            ])
            .output()
            .map_err(|e| format!("下载更新失败：{e}"))?;
        if !out.status.success() {
            return Err("准备安装包失败。".into());
        }
        let val: Value = serde_json::from_slice(&out.stdout)
            .map_err(|e| format!("解析下载结果失败：{e}"))?;
        val.get("path")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| "更新包路径无效。".to_owned())
    }

    pub fn stop_stream(&mut self) {
        self.stop_stream_processes_only();
        client_companion::stop_active_p2p_client_tunnel();
    }

    pub fn refresh_apps(&self, device: &DeviceEntry) -> Result<Vec<String>, String> {
        let target = self.resolve_device_endpoint(device, None)?;
        fetch_applist_via_stream(&self.paths.stream_bin, &target)
    }

    pub fn authorize_remote_companion(
        &self,
        host: &str,
        companion_port: u16,
    ) -> Result<String, String> {
        let _ = client_companion::run_stream_access_init(&self.paths.stream_bin)?;
        client_companion::read_companion_fingerprint_tcp(host, companion_port)
    }

    pub fn authorize_stream_host(
        &self,
        device: &DeviceEntry,
        password: Option<&str>,
        request_approval: bool,
    ) -> Result<AccessAuthOutcome, String> {
        if !self.paths.stream_bin.exists() {
            return Err(format!(
                "未找到 PiuLinkStream：{}",
                self.paths.stream_bin.display()
            ));
        }
        let resolved_target = self.resolve_device_endpoint(device, None)?;
        let host_only = extract_host_from_target(&resolved_target);
        let mut cmd = Command::new(&self.paths.stream_bin);
        cmd.arg("--piulink-access-authorize")
            .arg(format_host_port(host_only, 48011))
            .env("PIULINK_QT_HEADLESS", "1");
        if request_approval {
            cmd.arg("--request-approval");
        }
        if let Some(pwd) = password.filter(|p| !p.is_empty()) {
            cmd.env("PIULINK_ACCESS_PASSWORD", pwd);
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("调用设备授权组件失败：{e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            return Err(if err.is_empty() {
                "无法连接主机设备授权服务。".into()
            } else {
                err
            });
        }
        let val: Value = serde_json::from_slice(&out.stdout)
            .map_err(|e| format!("解析设备授权响应失败：{e}"))?;
        Ok(AccessAuthOutcome {
            status: val
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("Unavailable")
                .to_owned(),
            launch_permit: val
                .get("launchPermit")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            host_fingerprint: val
                .get("hostFingerprint")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        })
    }

    pub fn cancel_background_approval(&mut self) {
        self.approval_cancel.store(true, Ordering::Release);
        if let Some(mut child) = self.approval_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        g.approval_auth_result = None;
    }

    pub fn check_stream_exited(&mut self) -> Option<Option<String>> {
        if let Some(ref mut child) = self.stream_child {
            if let Ok(Some(status)) = child.try_wait() {
                self.stream_child = None;
                if let Some(mut ipc) = self.live_ipc.take() {
                    ipc.stop();
                }
                if let Some(mut p2p) = self.p2p_client_child.take() {
                    let _ = p2p.kill();
                    let _ = p2p.wait();
                }
                client_companion::stop_active_p2p_client_tunnel();
                {
                    let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                    g.live_session_id = None;
                    g.live_telemetry = None;
                    g.active_stream_host = None;
                    g.active_stream_app = None;
                }
                let err = if status.success() {
                    None
                } else {
                    let g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                    g.stream_last_error
                        .clone()
                        .or_else(|| Some(format!("串流进程异常退出（{status}）。")))
                };
                return Some(err);
            }
        }
        None
    }

    pub fn take_approval_auth_result(&mut self) -> Option<Result<AccessAuthOutcome, String>> {
        let res = {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.approval_auth_result.take()
        };
        if res.is_some() {
            if let Some(mut child) = self.approval_child.take() {
                let _ = child.wait();
            }
        }
        res
    }

    pub fn start_background_approval(&mut self, device: &DeviceEntry) {
        self.cancel_background_approval();
        if !self.paths.stream_bin.exists() {
            return;
        }
        let resolved_target = match self.resolve_device_endpoint(device, None) {
            Ok(t) => t,
            Err(err) => {
                let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                g.approval_auth_result = Some(Err(err));
                g.dirty = true;
                return;
            }
        };
        let host_only = extract_host_from_target(&resolved_target);
        let cancel = Arc::new(AtomicBool::new(false));
        self.approval_cancel = Arc::clone(&cancel);
        let Ok(mut child) = Command::new(&self.paths.stream_bin)
            .arg("--piulink-access-authorize")
            .arg(format_host_port(host_only, 48011))
            .arg("--request-approval")
            .env("PIULINK_QT_HEADLESS", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        else {
            return;
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        self.approval_child = Some(child);
        let shared = Arc::clone(&self.shared);
        thread::spawn(move || {
            let mut out_bytes = Vec::new();
            if let Some(mut out) = stdout {
                let _ = out.read_to_end(&mut out_bytes);
            }
            let mut err_bytes = Vec::new();
            if let Some(mut err) = stderr {
                let _ = err.read_to_end(&mut err_bytes);
            }
            if cancel.load(Ordering::Acquire) {
                return;
            }
            let parsed = if out_bytes.is_empty() {
                let s = String::from_utf8_lossy(&err_bytes).trim().to_owned();
                Err(if s.is_empty() {
                    "等待主机确认连接已中断，请输入连接密码。".into()
                } else {
                    s
                })
            } else {
                serde_json::from_slice::<Value>(&out_bytes)
                    .map(|val| AccessAuthOutcome {
                        status: val
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("Unavailable")
                            .to_owned(),
                        launch_permit: val
                            .get("launchPermit")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned),
                        host_fingerprint: val
                            .get("hostFingerprint")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                    })
                    .map_err(|e| {
                        let s = String::from_utf8_lossy(&err_bytes).trim().to_owned();
                        if s.is_empty() {
                            format!("解析主机批准结果失败：{e}")
                        } else {
                            s
                        }
                    })
            };
            let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
            g.approval_auth_result = Some(parsed);
            g.dirty = true;
        });
    }

    pub fn launch_stream(
        &mut self,
        device: &DeviceEntry,
        app_name: &str,
        stream: &StreamSettingsState,
        configured_servers: &[String],
        launch_permit: Option<&str>,
    ) -> Result<(), String> {
        let raw_target = selected_raw_target(device);
        let keep_invite = (raw_target.starts_with("https://") || raw_target.starts_with("http://"))
            .then_some(raw_target);
        self.stop_stream_processes_only();
        client_companion::stop_active_p2p_client_tunnel_unless(keep_invite);

        if !self.paths.stream_bin.exists() {
            return Err(format!(
                "未找到 PiuLinkStream：{}",
                self.paths.stream_bin.display()
            ));
        }
        let app = app_name.trim();
        if app.is_empty() || app.starts_with('-') {
            return Err("请选择有效的应用。".into());
        }
        let target = self.resolve_device_endpoint(device, Some(configured_servers))?;

        let host_only = extract_host_from_target(&target).to_owned();
        let (req_w, req_h) = stream
            .resolution
            .split_once('x')
            .or_else(|| stream.resolution.split_once('X'))
            .and_then(|(w, h)| Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?)))
            .unwrap_or((1920, 1080));
        let req_fps = stream.fps.trim().parse::<u32>().unwrap_or(60);
        let req_disp = (!stream.display_id.is_empty()).then_some(stream.display_id.as_str());
        let lease = request_companion_lease(
            &host_only,
            48011,
            req_disp,
            req_w,
            req_h,
            req_fps,
            stream.display_scale_percent,
            stream.gather_windows,
            launch_permit,
        );

        let shared_ipc = Arc::clone(&self.shared);
        let ipc = LiveStreamIpc::start(move |line| {
            if let Ok(val) = serde_json::from_str::<Value>(&line) {
                let mut g = shared_ipc.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(sid) = val
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    g.live_session_id = Some(sid.trim().to_owned());
                    g.dirty = true;
                }
                if let Some(fps) = val.get("fps").and_then(Value::as_f64) {
                    let rendered_fps = val
                        .get("renderedFps")
                        .and_then(Value::as_f64)
                        .unwrap_or(fps);
                    let received_mbps = val
                        .get("receivedMbps")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let loss_percent = val
                        .get("lossPercent")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0);
                    let rtt_ms = val
                        .get("rttMs")
                        .and_then(|v| v.as_f64().or_else(|| v.as_i64().map(|n| n as f64)))
                        .unwrap_or(0.0);
                    g.live_telemetry = Some(LiveTelemetry {
                        fps,
                        rendered_fps,
                        received_mbps,
                        loss_percent,
                        rtt_ms,
                    });
                    g.dirty = true;
                }
            }
        });
        let ipc_path = ipc.as_ref().map(|i| i.socket_path().display().to_string());
        self.live_ipc = ipc;

        let is_fixed_bitrate =
            stream.bitrate_mode == "fixed" || stream.bitrate_mode == "manual";

        let args: Vec<String> = vec![
            "stream".into(),
            "--resolution".into(),
            stream.resolution.clone(),
            "--fps".into(),
            stream.fps.clone(),
            "--bitrate".into(),
            stream.bitrate.to_string(),
            "--display-mode".into(),
            stream.display_mode.clone(),
            "--video-codec".into(),
            stream.codec.clone(),
            "--audio-config".into(),
            stream.audio_mode.clone(),
            "--keep-awake".into(),
            "--game-optimization".into(),
            if stream.vsync { "--vsync" } else { "--no-vsync" }.into(),
            if stream.frame_pacing { "--frame-pacing" } else { "--no-frame-pacing" }.into(),
            if stream.multiple_gamepads { "--multi-controller" } else { "--no-multi-controller" }.into(),
            if stream.audio_on_host { "--audio-on-host" } else { "--no-audio-on-host" }.into(),
            if stream.mute_on_blur { "--mute-on-focus-loss" } else { "--no-mute-on-focus-loss" }.into(),
            if stream.background_gamepad { "--background-gamepad" } else { "--no-background-gamepad" }.into(),
            if stream.swap_gamepad_face_buttons { "--swap-gamepad-buttons" } else { "--no-swap-gamepad-buttons" }.into(),
            if stream.yuv444 { "--yuv444" } else { "--no-yuv444" }.into(),
            "--capture-system-keys".into(),
            stream.capture_system_keys.clone(),
            if stream.show_perf_overlay {
                "--performance-overlay"
            } else {
                "--no-performance-overlay"
            }
            .into(),
            if stream.hdr { "--hdr" } else { "--no-hdr" }.into(),
            if stream.desktop_mouse { "--absolute-mouse" } else { "--no-absolute-mouse" }.into(),
            target,
            app.to_owned(),
        ];

        let mut cmd = Command::new(&self.paths.stream_bin);
        cmd.args(&args)
            .env("PIULINK_QT_HEADLESS", "1")
            .env("PIULINK_MAC_RUST_CLIENT", "1")
            .env("PIULINK_REPORT_LIVE_STREAM_MODE", "1")
            .env("PIULINK_AUTO_BITRATE", if is_fixed_bitrate { "0" } else { "1" })
            .env(
                "PIULINK_AUTO_BITRATE_HOLD_QUALITY_ON_LOSS",
                if stream.hold_quality_on_loss { "1" } else { "0" },
            )
            .env("PIULINK_COLOR_RANGE", &stream.color_range)
            .env("PIULINK_DISPLAY_SCALE", stream.display_scale_percent.to_string())
            .env("PIULINK_CONTENT_ADAPTIVE", if stream.content_adaptive { "1" } else { "0" })
            .env("PIULINK_GATHER_WINDOWS", if stream.gather_windows { "1" } else { "0" })
            .env("PIULINK_HOST_MIC", &stream.host_microphone)
            .env(
                "PIULINK_AUTO_MIC_ON_DEMAND",
                if stream.auto_microphone_on_demand { "1" } else { "0" },
            )
            .env(
                "PIULINK_GAMEPAD_DEADZONE",
                stream.gamepad_deadzone_percent.to_string(),
            )
            .env(
                "PIULINK_CLIPBOARD_PRIVACY",
                if stream.clipboard_privacy_filter { "1" } else { "0" },
            )
            .env(
                "PIULINK_VIRTUAL_FILE_DRAG",
                if stream.virtual_file_drag { "1" } else { "0" },
            )
            .env("PIULINK_PRIVACY_SCREEN", if stream.privacy_screen { "1" } else { "0" })
            .env("PIULINK_PERF_OVERLAY", if stream.show_perf_overlay { "1" } else { "0" })
            .env("PIULINK_AUDIO_SINK", &stream.audio_sink)
            .env(
                "PIULINK_PORTRAIT_SUPER_SCREEN",
                if stream.portrait_super_screen { "1" } else { "0" },
            )
            .env("PIULINK_SMART_DISPLAY", if stream.smart_display { "1" } else { "0" })
            .env(
                "PIULINK_SHOW_VIRTUAL_GAMEPAD",
                if stream.show_virtual_gamepad { "1" } else { "0" },
            );
        if let Some(ref sock) = ipc_path {
            cmd.env("PIULINK_STREAM_IPC", sock);
        }
        if let Some(ref l) = lease {
            cmd.env("PIULINK_DISPLAY_LEASE", l);
        }
        if let Some(permit) = launch_permit.filter(|p| !p.is_empty()) {
            cmd.env("PIULINK_LAUNCH_PERMIT", permit);
        }
        if !stream.display_id.is_empty() {
            cmd.env("PIULINK_DISPLAY_ID", &stream.display_id);
        }
        if !stream.host_gamepad.is_empty() && stream.host_gamepad != "default" {
            cmd.env("PIULINK_HOST_GAMEPAD", &stream.host_gamepad);
        }
        {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.stream_last_error = None;
            g.live_session_id = lease.clone();
            g.live_telemetry = None;
            g.active_stream_host = Some(host_only.clone());
            g.active_stream_app = Some(app.to_owned());
        }
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("启动 PiuLinkStream 失败：{e}"))?;
        if let Some(stdout) = child.stdout.take() {
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if let Some(sid) = trimmed.strip_prefix("PIULINK_SESSION_ID=") {
                        let sid = sid.trim();
                        if !sid.is_empty() {
                            let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
                            g.live_session_id = Some(sid.to_owned());
                            g.dirty = true;
                        }
                    }
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        append_disk_log("stream.log", trimmed);
                        let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
                        g.stream_last_error = Some(trimmed.to_owned());
                    }
                }
            });
        }
        self.stream_child = Some(child);
        if stream.share_clipboard && stream.mac_clipboard {
            let cancel = Arc::new(AtomicBool::new(false));
            self.clipboard_cancel = Arc::clone(&cancel);
            let clip_host = host_only;
            thread::spawn(move || {
                sync_companion_clipboard(&clip_host, 48011, cancel);
            });
        }
        Ok(())
    }

    pub fn send_live_ipc_command(&self, payload: Value) -> Result<(), String> {
        let Some(ref ipc) = self.live_ipc else {
            return Err("当前没有活跃的串流 IPC 通道。".into());
        };
        ipc.send_command(&payload)
    }

    pub fn active_stream_host(&self) -> Option<String> {
        let g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        g.active_stream_host.clone()
    }

    pub fn active_session_id(&self) -> Option<String> {
        let g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        g.live_session_id.clone()
    }

    pub fn active_stream_app(&self) -> Option<String> {
        let g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        g.active_stream_app.clone()
    }

    pub fn resolve_companion_host(&self, device: &DeviceEntry) -> Result<String, String> {
        let resolved = self.resolve_device_endpoint(device, None)?;
        Ok(extract_host_from_target(&resolved).to_owned())
    }

    pub fn refresh_companion_displays(
        &self,
        device: &DeviceEntry,
    ) -> Result<Vec<CompanionDisplayItem>, String> {
        let host = self.resolve_companion_host(device)?;
        fetch_companion_displays(&host, 48011)
    }

    pub fn call_session_display(
        &self,
        device: Option<&DeviceEntry>,
        session_id_override: Option<&str>,
        action_payload: Value,
    ) -> Result<Value, String> {
        let host = match self.active_stream_host() {
            Some(h) => h,
            None => {
                let dev = device.ok_or_else(|| "当前未连接任何主机。".to_owned())?;
                self.resolve_companion_host(dev)?
            }
        };
        let session_id = session_id_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| self.active_session_id())
            .ok_or_else(|| "当前串流尚未建立伴随会话 sessionId。".to_owned())?;
        call_companion_session_display(&host, 48011, &session_id, action_payload)
    }

    pub fn transfer_roots(&self, device: &DeviceEntry) -> Result<Value, String> {
        let host = self.resolve_companion_host(device)?;
        companion_transfer_roots(&host, 48011)
    }

    pub fn transfer_list(&self, device: &DeviceEntry, path: &str) -> Result<Value, String> {
        let host = self.resolve_companion_host(device)?;
        companion_transfer_list(&host, 48011, path)
    }

    pub fn transfer_download(
        &self,
        device: &DeviceEntry,
        remote_path: &str,
        local_dest: Option<&str>,
    ) -> Result<PathBuf, String> {
        let host = self.resolve_companion_host(device)?;
        let dest = match local_dest.map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => PathBuf::from(p),
            None => {
                let raw_name = remote_path
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or("");
                let file_name = Path::new(raw_name)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && *s != "." && *s != ".." && !s.contains('\0'))
                    .unwrap_or("downloaded_file");
                file_inbox_dir().join(file_name)
            }
        };
        companion_transfer_download(&host, 48011, remote_path, &dest)
    }

    pub fn transfer_upload(
        &self,
        device: &DeviceEntry,
        local_path: &str,
        remote_dir: &str,
    ) -> Result<Value, String> {
        let host = self.resolve_companion_host(device)?;
        companion_transfer_upload(&host, 48011, Path::new(local_path), remote_dir)
    }
}
