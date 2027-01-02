use super::discovery::{
    extract_host_from_target, format_host_port, is_self_host_address, parse_serverinfo_xml,
};
use super::host_ipc::append_disk_log;
use super::paths::{app_support_dir, file_inbox_dir};
use super::MacRuntime;
use crate::client_companion::{
    self, active_p2p_companion_port, active_p2p_host_pin, call_companion_session_display,
    companion_transfer_download, companion_transfer_list, companion_transfer_roots,
    companion_transfer_upload, fetch_applist_via_stream_pinned, fetch_displays_for_peer,
    query_companion_display_tabs, request_companion_lease_with_resolution,
    switch_companion_display_and_build_tabs, sync_companion_clipboard,
    sync_companion_display_tabs_with_session, CompanionDisplayItem, LiveStreamIpc,
    LiveStreamIpcSender,
};
use crate::state::{
    extract_invite_host_pin_and_id, format_spec, resolve_effective_rules,
    DeviceEntry, KeyMapPreset, LiveTelemetry, StreamSettingsState,
};
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use uuid::Uuid;

// High-bit namespace for out-of-band macOS app display switches so they never
// collide with macos-player's sequential 1..N requestId counter.
static NEXT_EXTERNAL_DISPLAY_SWITCH_REQ_ID: AtomicU64 = AtomicU64::new((1u64 << 48) + 1);

fn next_external_display_switch_req_id() -> u64 {
    NEXT_EXTERNAL_DISPLAY_SWITCH_REQ_ID.fetch_add(1, Ordering::AcqRel)
}

fn parse_target_host_and_http_port(target: &str) -> (String, u16) {
    let trimmed = target.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((host, after)) = rest.split_once(']') {
            let port = after
                .strip_prefix(':')
                .and_then(|p| p.parse::<u16>().ok())
                .filter(|&p| p > 0)
                .unwrap_or(48989);
            return (host.to_owned(), port);
        }
    }
    if let Some((host, port_str)) = trimmed.rsplit_once(':') {
        if !host.contains(':') {
            if let Ok(port) = port_str.parse::<u16>() {
                if port > 0 {
                    return (host.to_owned(), port);
                }
            }
        }
    }
    (extract_host_from_target(trimmed).to_owned(), 48989)
}

#[test]
fn ipv6_tunnel_targets_preserve_brackets_and_distinct_ports() {
    let target = format_host_port("::1", 48989);
    assert_eq!(target, "[::1]:48989");
    let (host, http_port) = parse_target_host_and_http_port(&target);
    assert_eq!(host, "::1");
    assert_eq!(http_port, 48989);
    assert_eq!(format_host_port(extract_host_from_target(&target), 53002), "[::1]:53002");
    let server = std::net::TcpListener::bind("[::1]:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let worker = std::thread::spawn(move || {
        let (mut client, _) = server.accept().unwrap();
        let mut byte = [0];
        client.read_exact(&mut byte).unwrap();
        assert_eq!(byte, [2]);
        client.write_all(&[b'A'; 64]).unwrap();
    });
    let received = crate::client_companion::read_companion_fingerprint_tcp(&host, port).unwrap();
    assert_eq!(received, "A".repeat(64));
    worker.join().unwrap();
}

pub(super) fn resolve_companion_port_for_target(target: &str) -> u16 {
    if let Some(port) = active_p2p_companion_port(target) {
        if port > 0 {
            return port;
        }
    }
    let (host, http_port) = parse_target_host_and_http_port(target);
    let authority = format_host_port(&host, http_port);
    let Some(addr) = authority.to_socket_addrs().ok().and_then(|mut it| it.next()) else {
        return 48011;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(800)) else {
        return 48011;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let req = format!("GET /serverinfo HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).is_err() {
        return 48011;
    }
    let mut buf = Vec::with_capacity(4096);
    let _ = stream.take(16384).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    if !text.starts_with("HTTP/") {
        return 48011;
    }
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or(&text);
    parse_serverinfo_xml(body)
        .and_then(|info| info.companion_port)
        .filter(|&port| port > 0)
        .unwrap_or(48011)
}

pub struct AccessAuthOutcome {
    pub status: String,
    pub launch_permit: Option<String>,
    pub host_fingerprint: String,
}

pub(super) fn selected_raw_target(device: &DeviceEntry) -> &str {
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

fn local_main_display_pixel_size() -> Option<(u32, u32)> {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayPixelsWide(display: u32) -> usize;
        fn CGDisplayPixelsHigh(display: u32) -> usize;
    }
    let main_id = unsafe { CGMainDisplayID() };
    if main_id == 0 {
        return None;
    }
    let w = unsafe { CGDisplayPixelsWide(main_id) };
    let h = unsafe { CGDisplayPixelsHigh(main_id) };
    let w = u32::try_from(w).ok()?;
    let h = u32::try_from(h).ok()?;
    (w >= 320 && h >= 240).then_some((w, h))
}

fn stop_child_gracefully(child: &mut Child, wait_budget: Duration) {
    #[cfg(unix)]
    {
        let pid = child.id() as libc::pid_t;
        if pid > 0 {
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
            let deadline = std::time::Instant::now() + wait_budget;
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => return,
                    Ok(None) if std::time::Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(20));
                    }
                    _ => break,
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = wait_budget;
    let _ = child.kill();
    let _ = child.wait();
}

impl MacRuntime {
    fn stop_stream_processes_only(&mut self) {
        self.clipboard_cancel.store(true, Ordering::Release);
        self.active_companion = None;
        if let Some(ref ipc) = self.live_ipc {
            let _ = ipc.send_command(&json!({ "protocolVersion": 1, "command": "stop" }));
        }
        if let Some(mut ipc) = self.live_ipc.take() {
            ipc.stop();
        }
        if let Some(mut p2p) = self.p2p_client_child.take() {
            stop_child_gracefully(&mut p2p, Duration::from_millis(250));
        }
        if let Some(mut child) = self.stream_child.take() {
            stop_child_gracefully(&mut child, Duration::from_millis(400));
        }
        let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        g.live_session_id = None;
        g.live_telemetry = None;
        g.live_mic_available = None;
        g.live_mic_state = None;
        g.live_mic_detail = None;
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
        let mut peers = peers_val["peers"].as_array().into_iter().flatten()
            .filter(|peer| peer["transferReady"] == true)
            .filter_map(|peer| peer["id"].as_str());
        let peer_id = peers.next().ok_or_else(|| "尚无可接收文件的已连接设备。".to_owned())?;
        if peers.next().is_some() {
            return Err("有多台接收设备，请从文件传输页选择目标主机。".to_owned());
        }
        // The Host owns directory packing and the associated temporary files.
        let body = json!({ "peerId": peer_id, "path": src, "directory": is_dir }).to_string();
        let reply = self.send_ipc("File send reply ", |id| format!("file-send {id} {body}"))?;
        let result: Value = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
        if result["ok"] != true {
            return Err(result["error"].as_str().unwrap_or("文件发送失败。").to_owned());
        }
        Ok(format!("已发送：{}", src.file_name().and_then(|n| n.to_str()).unwrap_or(path_str)))
    }

    pub fn probe_companion_fingerprint(&self, host: &str, companion_port: u16) -> Result<String, String> {
        crate::client_companion::read_companion_fingerprint_tcp(host, companion_port)
    }

    pub fn check_updates_release(
        &self,
        installed: &str,
    ) -> Result<Option<crate::state::UpdateReleaseInfo>, String> {
        let Some(ref bin) = self.paths.direct_bin else {
            return Err("未找到更新组件 piulink-direct。".into());
        };
        Self::check_updates_with(bin, installed)
    }

    pub(super) fn check_updates_with(
        bin: &Path,
        installed: &str,
    ) -> Result<Option<crate::state::UpdateReleaseInfo>, String> {
        let channel = if cfg!(target_arch = "aarch64") { "mac-arm64" } else { "mac-x64" };
        let stdout = super::paths::run_bounded_cmd(
            bin, &["update", "check", channel, installed], Duration::from_secs(30),
        ).map_err(|e| format!("检查更新失败：{e}"))?;
        crate::state::parse_direct_update_check_json(&stdout, installed)
    }

    pub fn check_updates(&self, installed: &str) -> Result<String, String> {
        if let Some(rel) = self.check_updates_release(installed)? {
            return Ok(format!("发现新版本 v{}（当前 v{}）。", rel.version, installed));
        }
        Ok(format!("当前已是最新版本（v{installed}）。"))
    }

    pub fn check_updates_json(&self, installed: &str) -> Result<(String, String), String> {
        match self.check_updates_release(installed)? {
            Some(rel) => Ok((rel.version, rel.name)),
            None => Ok((installed.to_owned(), String::new())),
        }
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
            let stderr = String::from_utf8_lossy(&out.stderr);
            let detail = stderr.trim();
            let stdout = String::from_utf8_lossy(&out.stdout);
            let fallback = stdout.trim();
            let hint = if !detail.is_empty() {
                detail
            } else if !fallback.is_empty() {
                fallback
            } else {
                ""
            };
            return Err(if hint.is_empty() {
                format!("准备安装包失败（退出码 {}）。", out.status)
            } else {
                format!("准备安装包失败：{hint}")
            });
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
        let (pin, host_id) = resolve_device_pin_context(device, Some(&target));
        fetch_applist_via_stream_pinned(
            &self.paths.stream_bin,
            &target,
            pin.as_deref(),
            host_id.as_deref(),
        )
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
        let (known_pin, host_id) = resolve_device_pin_context(device, Some(&resolved_target));
        let mut cmd = Command::new(&self.paths.stream_bin);
        cmd.arg("--piulink-access-authorize")
            .arg(format_host_port(host_only, resolve_companion_port_for_target(&resolved_target)))
            .env("PIULINK_QT_HEADLESS", "1");
        if let Some(ref pin) = known_pin {
            cmd.arg("--host-pin")
                .arg(pin)
                .env("PIULINK_HOST_PIN", pin);
        } else if password.is_none() && (!device.paired || request_approval) {
            cmd.env("PIULINK_TRUST_FIRST_USE", "1");
        }
        if let Some(ref id) = host_id {
            cmd.env("PIULINK_HOST_ID", id);
        }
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
        let outcome = AccessAuthOutcome {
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
        };
        if outcome.status == "Authorized" && !outcome.host_fingerprint.is_empty() {
            let persist_id = host_id.as_deref().unwrap_or(&device.id);
            super::persistence::save_device_pin(persist_id, &outcome.host_fingerprint);
        }
        Ok(outcome)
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
                self.clipboard_cancel.store(true, Ordering::Release);
                self.active_companion = None;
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
                    g.live_mic_available = None;
                    g.live_mic_state = None;
                    g.live_mic_detail = None;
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
        let (known_pin, host_id) = resolve_device_pin_context(device, Some(&resolved_target));
        let device_id_for_pin = host_id.clone().unwrap_or_else(|| device.id.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        self.approval_cancel = Arc::clone(&cancel);
        let mut cmd = Command::new(&self.paths.stream_bin);
        cmd.arg("--piulink-access-authorize")
            .arg(format_host_port(host_only, resolve_companion_port_for_target(&resolved_target)))
            .arg("--request-approval")
            .env("PIULINK_QT_HEADLESS", "1");
        if let Some(ref pin) = known_pin {
            cmd.arg("--host-pin")
                .arg(pin)
                .env("PIULINK_HOST_PIN", pin);
        } else {
            cmd.env("PIULINK_TRUST_FIRST_USE", "1");
        }
        if let Some(ref id) = host_id {
            cmd.env("PIULINK_HOST_ID", id);
        }
        let Ok(mut child) = cmd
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
            if let Ok(ref out) = parsed {
                if out.status == "Authorized" && !out.host_fingerprint.is_empty() {
                    super::persistence::save_device_pin(&device_id_for_pin, &out.host_fingerprint);
                }
            }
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
        let (known_pin, host_id) = resolve_device_pin_context(device, Some(&target));

        let host_only = extract_host_from_target(&target).to_owned();
        let companion_port = resolve_companion_port_for_target(&target);
        let req_fps = stream.fps.trim().parse::<u32>().unwrap_or(60);
        let req_disp = (!stream.display_id.is_empty()).then_some(stream.display_id.as_str());
        let peer = client_companion::CompanionTarget {
            host: host_only.clone(),
            port: companion_port,
            pin: known_pin.clone().unwrap_or_default(),
        };
        let (lease, host_display_size) = request_companion_lease_with_resolution(
            &peer,
            req_disp,
            1920,
            1080,
            req_fps,
            stream.display_scale_percent,
            stream.gather_windows,
            launch_permit,
        );
        let client_display_size = if stream
            .resolution
            .trim()
            .eq_ignore_ascii_case("match_client")
        {
            local_main_display_pixel_size()
        } else {
            None
        };
        let (req_w, req_h) = crate::actions::helpers::resolve_effective_launch_resolution(
            &stream.resolution,
            host_display_size,
            client_display_size,
        );
        let effective_resolution = format!("{req_w}x{req_h}");
        let effective_codec = crate::actions::helpers::resolve_effective_launch_codec(
            &stream.codec,
            req_w,
            req_h,
            req_fps,
            stream.hdr,
            stream.yuv444,
        );

        let shared_ipc = Arc::clone(&self.shared);
        let ipc_sender_slot: Arc<std::sync::Mutex<Option<LiveStreamIpcSender>>> =
            Arc::new(std::sync::Mutex::new(None));
        let ipc_sender_for_cb = Arc::clone(&ipc_sender_slot);
        let latest_select_req_id = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let peer_for_ipc_cb = peer.clone();
        let ipc = LiveStreamIpc::start(move |line| {
            if let Ok(val) = serde_json::from_str::<Value>(&line) {
                let mut select_req: Option<(u32, String, Option<u64>, Option<String>)> = None;
                {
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
                    if let Some(avail) = val.get("micAvailable").and_then(Value::as_bool) {
                        if g.live_mic_available != Some(avail) {
                            g.live_mic_available = Some(avail);
                            g.dirty = true;
                        }
                    }
                    if let Some(st) = val.get("micState").and_then(Value::as_str) {
                        if g.live_mic_state.as_deref() != Some(st) {
                            g.live_mic_state = Some(st.to_owned());
                            g.dirty = true;
                        }
                    }
                    if let Some(detail) = val.get("micDetail").and_then(Value::as_str) {
                        if g.live_mic_detail.as_deref() != Some(detail) {
                            g.live_mic_detail = Some(detail.to_owned());
                            g.dirty = true;
                        }
                    }
                    if let Some(sel) = val.get("selectDisplay") {
                        let disp_idx = sel
                            .get("displayIndex")
                            .and_then(Value::as_u64)
                            .unwrap_or(0) as u32;
                        let disp_id = sel
                            .get("displayId")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_owned();
                        let req_id = sel.get("requestId").and_then(Value::as_u64);
                        select_req = Some((disp_idx, disp_id, req_id, g.live_session_id.clone()));
                    }
                }
                if let Some((disp_idx, disp_id, req_id, session_id)) = select_req {
                    if let Some(rid) = req_id {
                        latest_select_req_id.fetch_max(rid, Ordering::AcqRel);
                    }
                    let sender_opt = ipc_sender_for_cb
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();
                    if let Some(sender) = sender_opt {
                        let peer_sw = peer_for_ipc_cb.clone();
                        let latest_req = Arc::clone(&latest_select_req_id);
                        thread::spawn(move || {
                            let result = switch_companion_display_and_build_tabs(
                                &peer_sw,
                                session_id.as_deref(),
                                disp_idx,
                                &disp_id,
                            );
                            // Drop stale out-of-order responses if a newer switch request arrived.
                            if let Some(rid) = req_id {
                                if latest_req.load(Ordering::Acquire) > rid {
                                    return;
                                }
                            }
                            let effective_req_id =
                                req_id.unwrap_or_else(next_external_display_switch_req_id);
                            match result {
                                Ok(tabs) => {
                                    let payload = json!({
                                        "protocolVersion": 1,
                                        "command": "setDisplays",
                                        "displays": tabs,
                                        "switched": true,
                                        "requestId": effective_req_id,
                                    });
                                    let _ = sender.send_command(&payload);
                                }
                                Err(err) => {
                                    let payload = json!({
                                        "protocolVersion": 1,
                                        "command": "setDisplayFailed",
                                        "error": err,
                                        "requestId": effective_req_id,
                                    });
                                    let _ = sender.send_command(&payload);
                                }
                            }
                        });
                    }
                }
            }
        });
        if let Some(ref live) = ipc {
            *ipc_sender_slot.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(live.command_sender());
        }
        let ipc_path = ipc.as_ref().map(|i| i.socket_path().display().to_string());
        self.live_ipc = ipc;

        let is_fixed_bitrate =
            stream.bitrate_mode == "fixed" || stream.bitrate_mode == "manual";
        let cross_non_macos = !crate::state::is_likely_macos_host_with_os(None, &device.host_name, &device.name);
        let effective_key_rules = resolve_effective_rules(
            KeyMapPreset::parse(&stream.key_map_preset),
            cross_non_macos,
            &stream.key_mappings,
        );
        let key_map_spec = format_spec(&effective_key_rules);

        let mut args: Vec<String> = vec![
            "stream".into(),
            "--resolution".into(),
            effective_resolution,
            "--fps".into(),
            stream.fps.clone(),
            "--bitrate".into(),
            stream.bitrate.to_string(),
            "--display-mode".into(),
            stream.display_mode.clone(),
            "--video-codec".into(),
            effective_codec,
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
            "--cursor-scale".into(),
            stream.cursor_scale_percent.clamp(1, 200).to_string(),
            if stream.show_perf_overlay {
                "--performance-overlay"
            } else {
                "--no-performance-overlay"
            }
            .into(),
            if stream.hdr { "--hdr" } else { "--no-hdr" }.into(),
            if stream.desktop_mouse { "--absolute-mouse" } else { "--no-absolute-mouse" }.into(),
        ];
        if !key_map_spec.is_empty() {
            args.push("--key-map".into());
            args.push(key_map_spec.clone());
        }
        if let Some(ref pin) = known_pin {
            args.push("--host-pin".into());
            args.push(pin.clone());
        }
        args.push(target);
        args.push(app.to_owned());

        let mut cmd = Command::new(&self.paths.stream_bin);
        cmd.args(&args)
            .env("PIULINK_QT_HEADLESS", "1")
            .env("PIULINK_MAC_RUST_CLIENT", "1")
            .env("PIULINK_REPORT_LIVE_STREAM_MODE", "1")
            .env("PIULINK_AUTO_BITRATE", if is_fixed_bitrate { "0" } else { "1" })
            .env("PIULINK_AUTO_BITRATE_MODE", &stream.bitrate_mode)
            .env(
                "PIULINK_AUTO_BITRATE_HOLD_QUALITY_ON_LOSS",
                if stream.hold_quality_on_loss { "1" } else { "0" },
            )
            .env("PIULINK_COLOR_RANGE", &stream.color_range)
            .env("PIULINK_DISPLAY_SCALE", stream.display_scale_percent.to_string())
            .env(
                "PIULINK_CURSOR_SCALE_PERCENT",
                stream.cursor_scale_percent.clamp(1, 200).to_string(),
            )
            .env("PIULINK_CONTENT_ADAPTIVE", if stream.content_adaptive { "1" } else { "0" })
            .env("PIULINK_GATHER_WINDOWS", if stream.gather_windows { "1" } else { "0" })
            .env("PIULINK_HOST_MIC", &stream.host_microphone)
            .env("PIULINK_COMPANION_PORT", companion_port.to_string())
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
        if self.paths.mic_capture_bin.exists() {
            cmd.env("PIULINK_MIC_CAPTURE_BIN", &self.paths.mic_capture_bin);
        }
        if !key_map_spec.is_empty() {
            cmd.env("PIULINK_KEY_MAP", &key_map_spec);
        }
        if let Some(ref l) = lease {
            cmd.env("PIULINK_DISPLAY_LEASE", l);
        }
        if let Some(permit) = launch_permit.filter(|p| !p.is_empty()) {
            cmd.env("PIULINK_LAUNCH_PERMIT", permit);
        }
        if let Some(ref pin) = known_pin {
            cmd.env("PIULINK_HOST_PIN", pin);
        }
        if let Some(ref id) = host_id {
            cmd.env("PIULINK_HOST_ID", id);
        }
        if !stream.display_id.is_empty() {
            cmd.env("PIULINK_DISPLAY_ID", &stream.display_id);
        }
        cmd.env_remove("PIULINK_HOST_GAMEPAD");
        if matches!(stream.host_gamepad.as_str(), "auto" | "x360" | "ds4" | "ds5") {
            cmd.env("PIULINK_HOST_GAMEPAD", &stream.host_gamepad);
        }
        {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.stream_last_error = None;
            g.live_session_id = lease.clone();
            g.live_telemetry = None;
            g.live_mic_available = Some(self.paths.mic_capture_bin.exists());
            g.live_mic_state = Some("off".into());
            g.live_mic_detail = Some(String::new());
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
        if let Some(ref live) = self.live_ipc {
            let sender = live.command_sender();
            let peer_init = peer.clone();
            let shared_init = Arc::clone(&self.shared);
            let initial_pref = (!stream.display_id.is_empty()).then(|| stream.display_id.clone());
            thread::spawn(move || {
                let deadline = std::time::Instant::now() + Duration::from_secs(8);
                while !sender.is_connected() {
                    if sender.is_stopped() || std::time::Instant::now() >= deadline {
                        return;
                    }
                    thread::sleep(Duration::from_millis(60));
                }
                let sid = shared_init
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .live_session_id
                    .clone();
                if let Ok(tabs) = query_companion_display_tabs(
                    &peer_init,
                    sid.as_deref(),
                    initial_pref.as_deref(),
                ) {
                    if !tabs.is_empty() {
                        let _ = sender.send_command(&json!({
                            "protocolVersion": 1,
                            "command": "setDisplays",
                            "displays": tabs,
                        }));
                    }
                }
            });
        }
        self.active_companion = Some(peer);
        self.update_clipboard_sync(stream);
        Ok(())
    }

    pub fn update_clipboard_sync(&mut self, stream: &StreamSettingsState) {
        self.clipboard_cancel.store(true, Ordering::Release);
        if !stream.share_clipboard || !stream.mac_clipboard {
            return;
        }
        let Some(peer) = self.active_companion.clone().filter(|peer| !peer.pin.is_empty()) else {
            return;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.clipboard_cancel = Arc::clone(&cancel);
        let session_id = self.active_session_id();
        let privacy_filter = stream.clipboard_privacy_filter;
        thread::spawn(move || {
            sync_companion_clipboard(&peer, session_id.as_deref(), privacy_filter, cancel);
        });
    }

    pub fn send_live_ipc_command(&self, payload: Value) -> Result<(), String> {
        let Some(ref ipc) = self.live_ipc else {
            return Err("当前没有活跃的串流 IPC 通道。".into());
        };
        ipc.send_command(&payload)
    }

    pub fn toggle_live_mic(&self) -> Result<(), String> {
        {
            // Clear cached mic state so an immediate synchronous "off" reply still dirties
            // the UI snapshot and resets the optimistic "starting"/"stopping" button state.
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.live_mic_state = None;
        }
        self.send_live_ipc_command(json!({
            "protocolVersion": 1,
            "command": "toggleMic",
        }))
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
        let (host, port, pin) = self.paired_companion_endpoint(device)?;
        fetch_displays_for_peer(&host, port, Some(&pin))
    }

    pub fn call_session_display(
        &self,
        device: Option<&DeviceEntry>,
        session_id_override: Option<&str>,
        action_payload: Value,
    ) -> Result<Value, String> {
        let peer = if let Some(active) = &self.active_companion {
            active.clone()
        } else {
            let (host, port, pin) = self.paired_companion_endpoint(
                device.ok_or_else(|| "当前未连接任何主机。".to_owned())?,
            )?;
            client_companion::CompanionTarget { host, port, pin }
        };
        let session_id = session_id_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| self.active_session_id())
            .ok_or_else(|| "当前串流尚未建立伴随会话 sessionId。".to_owned())?;
        let is_switch = action_payload
            .get("action")
            .and_then(Value::as_str)
            .is_some_and(|a| a == "capture");
        let switch_req_id = is_switch.then(|| {
            action_payload
                .get("requestId")
                .and_then(Value::as_u64)
                .unwrap_or_else(next_external_display_switch_req_id)
        });
        let resp = call_companion_session_display(&peer, &session_id, action_payload)?;
        if let Some(ref live) = self.live_ipc {
            if resp.get("outputs").is_some() {
                let sender = live.command_sender();
                let resp_clone = resp.clone();
                thread::spawn(move || {
                    let tabs =
                        sync_companion_display_tabs_with_session(&peer, &resp_clone);
                    if !tabs.is_empty() {
                        let mut payload = json!({
                            "protocolVersion": 1,
                            "command": "setDisplays",
                            "displays": tabs,
                            "switched": is_switch,
                        });
                        if let Some(rid) = switch_req_id {
                            payload["requestId"] = json!(rid);
                        }
                        let _ = sender.send_command(&payload);
                    }
                });
            }
        }
        Ok(resp)
    }

    fn paired_companion_endpoint(&self, device: &DeviceEntry) -> Result<(String, u16, String), String> {
        let target = self.resolve_device_endpoint(device, None)?;
        let port = resolve_companion_port_for_target(&target);
        let (pin, _) = resolve_device_pin_context(device, Some(&target));
        let pin = pin.ok_or_else(|| client_companion::PAIRING_GUIDANCE.to_owned())?;
        Ok((extract_host_from_target(&target).to_owned(), port, pin))
    }

    pub fn check_system_ssh(&self, device: &DeviceEntry, target: &str) -> Result<(), String> {
        let (pin, _) = resolve_device_pin_context(device, Some(target));
        // Non-PiuLink SSH hosts do not advertise Companion capabilities.
        let Some(pin) = pin else { return Ok(()) };
        client_companion::check_system_ssh(
            extract_host_from_target(target),
            resolve_companion_port_for_target(target),
            &pin,
        )
    }

    pub fn transfer_roots(&self, device: &DeviceEntry) -> Result<Value, String> {
        let (host, port, pin) = self.paired_companion_endpoint(device)?;
        companion_transfer_roots(&host, port, &pin)
    }

    pub fn transfer_list(&self, device: &DeviceEntry, path: &str) -> Result<Value, String> {
        let (host, port, pin) = self.paired_companion_endpoint(device)?;
        companion_transfer_list(&host, port, path, &pin)
    }

    pub fn transfer_download(
        &self,
        device: &DeviceEntry,
        remote_path: &str,
        local_dest: Option<&str>,
    ) -> Result<PathBuf, String> {
        let (host, port, pin) = self.paired_companion_endpoint(device)?;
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
        companion_transfer_download(&host, port, remote_path, &dest, &pin)
    }

    pub fn transfer_upload(
        &self,
        device: &DeviceEntry,
        local_path: &str,
        remote_dir: &str,
    ) -> Result<Value, String> {
        use std::os::unix::fs::DirBuilderExt;
        let (host, port, pin) = self.paired_companion_endpoint(device)?;
        client_companion::check_peer_upload(&host, port, &pin)?;
        let src = Path::new(local_path);
        if !src.is_dir() {
            return companion_transfer_upload(&host, port, src, remote_dir, &pin);
        }
        let name = src.file_name().and_then(|s| s.to_str()).ok_or("无法打包该目录。")?;
        let folder = std::env::temp_dir().join(format!("piulink-dir-{}", Uuid::new_v4().simple()));
        fs::DirBuilder::new().mode(0o700).create(&folder).map_err(|e| e.to_string())?;
        let archive = folder.join(format!("{name}.tar"));
        let result = (|| {
            let status = Command::new(&self.paths.directory_transfer_bin)
                .arg("pack").arg(src).arg(&archive)
                .status().map_err(|e| format!("无法启动目录打包组件：{e}"))?;
            if !status.success() {
                return Err("文件夹打包失败，请检查权限和目录内容。".to_owned());
            }
            companion_transfer_upload(&host, port, &archive, remote_dir, &pin)
        })();
        let _ = fs::remove_file(archive);
        let _ = fs::remove_dir(folder);
        result
    }
}

fn resolve_device_pin_context(
    device: &DeviceEntry,
    resolved_target: Option<&str>,
) -> (Option<String>, Option<String>) {
    let mut host_pin: Option<String> = None;
    let mut host_id: Option<String> = (!device.id.trim().is_empty()).then(|| device.id.clone());

    if let Some(target) = resolved_target {
        if let Some((pin, id)) = active_p2p_host_pin(target) {
            host_pin = Some(pin);
            if !id.is_empty() {
                host_id = Some(id);
            }
        }
    }

    if host_pin.is_none() {
        let mut invite_candidates: Vec<&str> = Vec::new();
        if let Some(ref link) = device.invite_link {
            invite_candidates.push(link.as_str());
        }
        invite_candidates.push(device.address.as_str());
        for r in &device.routes {
            invite_candidates.push(r.address.as_str());
        }
        for candidate in invite_candidates {
            let (pin_opt, id_opt) = extract_invite_host_pin_and_id(candidate);
            if let Some(id) = id_opt {
                if host_id.is_none() {
                    host_id = Some(id);
                }
            }
            if let Some(pin) = pin_opt {
                host_pin = Some(pin);
                break;
            }
        }
    }

    if host_pin.is_none() {
        let pins = super::persistence::load_device_pins();
        if let Some(ref id) = host_id {
            host_pin = pins.get(&id.trim().to_ascii_lowercase()).cloned();
        }
        if host_pin.is_none() && !device.id.trim().is_empty() {
            host_pin = pins.get(&device.id.trim().to_ascii_lowercase()).cloned();
        }
    }

    if host_pin.is_none() {
        host_pin = lookup_stream_pinned_host(host_id.as_deref(), resolved_target);
    }

    (host_pin, host_id)
}

pub(super) fn lookup_stream_pinned_host(host_id: Option<&str>, resolved_target: Option<&str>) -> Option<String> {
    let path = app_support_dir().join("pinned_hosts.json");
    let raw = fs::read_to_string(&path).ok()?;
    let map: std::collections::BTreeMap<String, String> = serde_json::from_str(&raw).ok()?;
    let normalize = |pin: &str| {
        let t = pin.trim();
        (t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())).then(|| t.to_ascii_uppercase())
    };
    if let Some(id) = host_id.map(str::trim).filter(|s| !s.is_empty()) {
        let key = format!("id:{}", id.to_ascii_lowercase());
        if let Some(pin) = map.get(&key).and_then(|v| normalize(v)) {
            return Some(pin);
        }
    }
    if let Some(target) = resolved_target {
        let bare = extract_host_from_target(target)
            .trim()
            .trim_matches(['[', ']'])
            .to_ascii_lowercase();
        if !bare.is_empty()
            && bare != "localhost"
            && bare.parse::<std::net::IpAddr>().map_or(true, |ip| !ip.is_loopback())
        {
            if let Some(pin) = map.get(&bare).and_then(|v| normalize(v)) {
                return Some(pin);
            }
        }
    }
    None
}

#[cfg(test)]
mod pin_context_tests {
    use super::resolve_device_pin_context;
    use crate::state::DeviceEntry;

    #[test]
    fn resolve_device_pin_context_extracts_invite_pin_and_host_id() {
        let room = "0123456789abcdef".repeat(4);
        let host_id = "11111111-2222-4333-8444-555555555555";
        let host_key = "ef".repeat(32);
        let secret = "01".repeat(32);
        let dev = DeviceEntry {
            id: host_id.into(),
            name: "Mac Host".into(),
            host_name: "Mac Host".into(),
            remark: String::new(),
            address: format!("https://47.93.41.226:8443/piulink/join#{room}.{host_id}.{host_key}.{secret}."),
            favorite: false,
            paired: false,
            recent: false,
            authorization_required: false,
            invite: true,
            can_disconnect_p2p: false,
            mac_address: None,
            invite_link: None,
            access_marker: false,
            preferred_route_id: None,
            routes: Vec::new(),
            history: Vec::new(),
            apps: Vec::new(),
            stream_override: None,
        };
        let (pin, resolved_id) = resolve_device_pin_context(&dev, Some("127.0.0.1:48989"));
        assert_eq!(pin.as_deref(), Some("EF".repeat(32).as_str()));
        assert_eq!(resolved_id.as_deref(), Some(host_id));
    }
}
