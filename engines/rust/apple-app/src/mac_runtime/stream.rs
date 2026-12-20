use super::discovery::{extract_host_from_target, format_host_port, is_self_host_address};
use super::host_ipc::append_disk_log;
use super::paths::app_support_dir;
use super::MacRuntime;
use crate::client_companion::{
    self, fetch_applist_via_stream, request_companion_lease, sync_companion_clipboard,
    LiveStreamIpc,
};
use crate::state::{DeviceEntry, StreamSettingsState};
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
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
        let req_disp = (!stream.display_id.is_empty()).then_some(stream.display_id.as_str());
        let lease = request_companion_lease(&host_only, 48011, req_disp);

        let mic_session: Arc<std::sync::Mutex<Option<crate::client_companion::MacMicrophoneSession>>> =
            Arc::new(std::sync::Mutex::new(None));
        let mic_host = host_only.clone();
        let mic_bin = self.paths.host_dir.join("../../PiuLinkMicrophoneCapture");
        let mic_bin_resolved = if mic_bin.exists() {
            mic_bin
        } else {
            self.paths.microphone_bin.clone()
        };
        let mic_session_ipc = Arc::clone(&mic_session);
        let ipc = LiveStreamIpc::start(move |line| {
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&line) else {
                return;
            };
            if val.get("type").and_then(|v| v.as_str()) != Some("action") {
                return;
            }
            let cmd = val.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
            if cmd == "toggle-mic" {
                let mut guard = mic_session_ipc.lock().unwrap_or_else(|e| e.into_inner());
                if guard.is_some() {
                    *guard = None;
                } else if let Ok(sess) = crate::client_companion::MacMicrophoneSession::start(
                    mic_host.clone(),
                    48011,
                    mic_bin_resolved.clone(),
                ) {
                    *guard = Some(sess);
                }
            }
        });
        let ipc_path = ipc.as_ref().map(|i| i.socket_path().display().to_string());
        self.live_ipc = ipc;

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
            "--no-performance-overlay".into(),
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
            .env("PIULINK_AUTO_BITRATE", if stream.bitrate_mode == "manual" { "0" } else { "1" })
            .env("PIULINK_AUTO_BITRATE_HOLD_QUALITY_ON_LOSS", if stream.hold_quality_on_loss { "1" } else { "0" });
        if let Some(ref sock) = ipc_path {
            cmd.env("PIULINK_STREAM_IPC", sock);
        }
        cmd.env("PIULINK_COMPANION_HOST", &host_only);
        cmd.env("PIULINK_COMPANION_PORT", "48011");
        if self.paths.microphone_bin.exists() {
            cmd.env("PIULINK_MIC_CAPTURE_BIN", &self.paths.microphone_bin);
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
        }
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("启动 PiuLinkStream 失败：{e}"))?;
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
}
