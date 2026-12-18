#![cfg(target_os = "macos")]

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDisplayItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub refresh_rate: u32,
}

pub struct LiveStreamIpc {
    socket_path: PathBuf,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl LiveStreamIpc {
    pub fn start(
        on_telemetry: impl Fn(String) + Send + 'static,
    ) -> Option<Self> {
        let dir = std::env::temp_dir().join(format!("pl-ipc-{}", &Uuid::new_v4().simple().to_string()[..12]));
        std::fs::create_dir_all(&dir).ok()?;
        let sock_path = dir.join("s.sock");
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).ok()?;
        let _ = listener.set_nonblocking(true);

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let sock_clone = sock_path.clone();
        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        let reader = BufReader::new(stream);
                        for line in reader.lines().map_while(Result::ok) {
                            if stop_bg.load(Ordering::Relaxed) {
                                break;
                            }
                            if !line.trim().is_empty() {
                                on_telemetry(line);
                            }
                        }
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => break,
                }
            }
            let _ = std::fs::remove_file(&sock_clone);
            if let Some(parent) = sock_clone.parent() {
                let _ = std::fs::remove_dir(parent);
            }
        });
        Some(Self {
            socket_path: sock_path,
            stop,
            handle: Some(handle),
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for LiveStreamIpc {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn run_stream_access_init(stream_bin: &Path) -> Result<String, String> {
    let out = Command::new(stream_bin)
        .arg("--piulink-access-init")
        .env("PIULINK_QT_HEADLESS", "1")
        .output()
        .map_err(|e| format!("初始化串流身份失败：{e}"))?;
    let pin = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if out.status.success() && pin.len() == 64 && pin.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(pin)
    } else {
        Err("当前串流组件不支持设备访问授权初始化。".into())
    }
}

pub fn sign_device_proof(
    stream_bin: &Path,
    signer_bin: Option<&Path>,
    host_pin: &str,
    nonce: &str,
    stream_pin: &str,
) -> Result<(String, String), String> {
    let out = if let Some(signer) = signer_bin.filter(|p| p.exists()) {
        Command::new(signer)
            .args([host_pin, nonce, stream_pin])
            .output()
            .map_err(|e| format!("调用 PiuLinkDeviceSigner 失败：{e}"))?
    } else {
        Command::new(stream_bin)
            .args(["--piulink-access-sign", host_pin, nonce, stream_pin])
            .env("PIULINK_QT_HEADLESS", "1")
            .output()
            .map_err(|e| format!("调用串流签名器失败：{e}"))?
    };
    if !out.status.success() {
        return Err("设备身份签名失败。".into());
    }
    let val: Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("解析设备签名结果失败：{e}"))?;
    let key = val.get("key").and_then(Value::as_str).unwrap_or("").to_owned();
    let sig = val.get("signature").and_then(Value::as_str).unwrap_or("").to_owned();
    if key.is_empty() || sig.is_empty() {
        return Err("设备签名返回空凭证。".into());
    }
    Ok((key, sig))
}

pub fn read_companion_fingerprint_tcp(host: &str, port: u16) -> Result<String, String> {
    let addr: SocketAddr = format!("{host}:{port}")
        .to_socket_addrs()
        .ok()
        .and_then(|mut it| it.next())
        .ok_or_else(|| format!("无法解析伴随服务地址 {host}:{port}"))?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|e| format!("连接伴随服务 {port} 失败：{e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    stream
        .write_all(&[0x02])
        .map_err(|e| format!("写入伴随握手字节失败：{e}"))?;
    let mut buf = [0u8; 64];
    stream
        .read_exact(&mut buf)
        .map_err(|e| format!("读取伴随主机指纹失败：{e}"))?;
    let fp = String::from_utf8_lossy(&buf).to_string();
    if fp.len() == 64 && fp.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(fp)
    } else {
        Err("伴随主机返回了无效指纹。".into())
    }
}

pub fn fetch_applist_via_stream(stream_bin: &Path, target: &str) -> Result<Vec<String>, String> {
    let out = Command::new(stream_bin)
        .args(["list", target])
        .env("PIULINK_QT_HEADLESS", "1")
        .output()
        .map_err(|e| format!("读取应用列表失败：{e}"))?;
    if !out.status.success() {
        return Err("获取主机应用列表失败，请确认已完成授权。".into());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut apps: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("Redirecting log"))
        .map(ToOwned::to_owned)
        .collect();
    if apps.is_empty() {
        apps.push("Desktop".into());
    }
    Ok(apps)
}

#[derive(Clone, Debug)]
pub struct ResolvedP2pInvite {
    pub service_base: String,
    pub addresses: Vec<String>,
}

fn curl_post_json_status(url: &str, body: &str, max_time_secs: u64) -> Result<(u16, String), String> {
    let out = Command::new("/usr/bin/curl")
        .args([
            "-sS",
            "--http1.1",
            "--connect-timeout",
            "4",
            "--max-time",
            &max_time_secs.to_string(),
            "-X",
            "POST",
            "-H",
            "Content-Type: application/json",
            "-w",
            "\n__STATUS:%{http_code}",
            "-d",
            body,
            url,
        ])
        .output()
        .map_err(|e| format!("请求 {url} 失败：{e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(format!("请求 {url} 失败：{err}"));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (body_part, status_part) = text
        .rsplit_once("\n__STATUS:")
        .ok_or_else(|| format!("解析 {url} 响应状态失败"))?;
    let code = status_part
        .trim()
        .parse::<u16>()
        .map_err(|_| format!("解析 {url} HTTP 状态码失败"))?;
    Ok((code, body_part.to_owned()))
}

/// Concurrently races `v1/resolve` across all candidate rendezvous servers using
/// `std::thread` + `std::sync::mpsc::channel` and returns the first server that succeeds.
pub fn resolve_p2p_invite_client(
    direct_bin: &Path,
    candidate_servers: Vec<String>,
    room: &str,
    host_id: &str,
) -> Result<ResolvedP2pInvite, String> {
    let servers = crate::state::normalize_rendezvous_server_list(&candidate_servers);
    if !direct_bin.exists() {
        return Ok(ResolvedP2pInvite {
            service_base: servers[0].clone(),
            addresses: Vec::new(),
        });
    }
    let body = json!({ "room": room, "hostId": host_id }).to_string();
    let (tx, rx) = mpsc::channel::<Result<ResolvedP2pInvite, String>>();
    let total = servers.len();

    for base in servers {
        let tx_clone = tx.clone();
        let body_clone = body.clone();
        thread::spawn(move || {
            let url = format!("{base}v1/resolve");
            let res = match curl_post_json_status(&url, &body_clone, 5) {
                Ok((code, resp)) if (200..300).contains(&code) => {
                    let val: Value = serde_json::from_str(&resp).unwrap_or(Value::Null);
                    let addrs = val
                        .get("addresses")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(ToOwned::to_owned)
                                .collect()
                        })
                        .unwrap_or_default();
                    Ok(ResolvedP2pInvite {
                        service_base: base,
                        addresses: addrs,
                    })
                }
                Ok((code, resp)) => Err(format!("解析 P2P 邀请失败 ({url}) HTTP {code}: {}", resp.trim())),
                Err(e) => Err(e),
            };
            let _ = tx_clone.send(res);
        });
    }
    drop(tx);

    let mut fallback_ok: Option<ResolvedP2pInvite> = None;
    let mut last_err = String::from("所有打洞服务器均未响应。");
    for _ in 0..total {
        match rx.recv() {
            Ok(Ok(resolved)) => {
                if !resolved.addresses.is_empty() {
                    return Ok(resolved);
                }
                if fallback_ok.is_none() {
                    fallback_ok = Some(resolved);
                }
            }
            Ok(Err(err)) => {
                last_err = err;
            }
            Err(_) => break,
        }
    }
    if let Some(ok) = fallback_ok {
        Ok(ok)
    } else {
        Err(last_err)
    }
}

/// Concurrently races `v2/open` across all candidate rendezvous servers and returns the
/// first `(service_base, response_json)` that succeeds immediately.
pub fn race_p2p_open_client(
    candidate_servers: Vec<String>,
    open_payload: &Value,
) -> Result<(String, Value), String> {
    let servers = crate::state::normalize_rendezvous_server_list(&candidate_servers);
    let body = serde_json::to_string(open_payload)
        .map_err(|e| format!("序列化 P2P open 请求失败：{e}"))?;
    let (tx, rx) = mpsc::channel::<Result<(String, Value), String>>();
    let total = servers.len();

    for base in servers {
        let tx_clone = tx.clone();
        let body_clone = body.clone();
        thread::spawn(move || {
            let url = format!("{base}v2/open");
            let res = match curl_post_json_status(&url, &body_clone, 8) {
                Ok((code, resp)) if (200..300).contains(&code) => {
                    match serde_json::from_str::<Value>(&resp) {
                        Ok(val) => Ok((base, val)),
                        Err(e) => Err(format!("解析 P2P open 响应失败 ({url})：{e}")),
                    }
                }
                Ok((code, resp)) => Err(format!("P2P open 失败 ({url}) HTTP {code}: {}", resp.trim())),
                Err(e) => Err(e),
            };
            let _ = tx_clone.send(res);
        });
    }
    drop(tx);

    let mut last_err = String::from("所有打洞服务器 v2/open 均失败。");
    for _ in 0..total {
        match rx.recv() {
            Ok(Ok(winner)) => return Ok(winner),
            Ok(Err(err)) => last_err = err,
            Err(_) => break,
        }
    }
    Err(last_err)
}

/// Races `v2/open` across all candidate servers and spawns `piulink-direct` against
/// whichever server succeeds first.
pub fn spawn_p2p_client_tunnel_race(
    direct_bin: &Path,
    candidate_servers: Vec<String>,
    open_payload: &Value,
    transport_key: &str,
) -> Result<(String, Child, u16), String> {
    let (winning_base, resp) = race_p2p_open_client(candidate_servers, open_payload)?;
    let lease_id = resp
        .get("leaseId")
        .or_else(|| resp.get("id"))
        .and_then(Value::as_str)
        .ok_or_else(|| "打洞响应缺少 leaseId。".to_owned())?;
    let ticket = resp
        .get("ticket")
        .and_then(Value::as_str)
        .ok_or_else(|| "打洞响应缺少 ticket。".to_owned())?;
    let (child, local_port) =
        spawn_p2p_client_tunnel(direct_bin, &winning_base, lease_id, ticket, transport_key)?;
    Ok((winning_base, child, local_port))
}

pub fn spawn_p2p_client_tunnel(
    direct_bin: &Path,
    service_base: &str,
    lease_id: &str,
    ticket: &str,
    transport_key: &str,
) -> Result<(Child, u16), String> {
    let probe = std::net::TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("分配本地隧道端口失败：{e}"))?;
    let local_port = probe.local_addr().map(|a| a.port()).unwrap_or(48989);
    drop(probe);

    let cfg = json!({
        "role": "source",
        "clientId": "source",
        "listenHost": "127.0.0.1",
        "ephemeralFilePort": true,
        "lease": {
            "serviceBase": service_base,
            "leaseId": lease_id,
            "ticket": ticket,
            "transportKey": transport_key,
            "sourceClientId": "source",
            "hostClientId": "host",
        }
    });
    let mut child = Command::new(direct_bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动 P2P 客户端隧道失败：{e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "{cfg}");
    }
    Ok((child, local_port))
}

pub fn fetch_companion_displays(host: &str, companion_port: u16) -> Result<Vec<CompanionDisplayItem>, String> {
    let url = format!("https://{host}:{companion_port}/v1/displays");
    let out = Command::new("/usr/bin/curl")
        .args(["-sk", "--max-time", "3", &url])
        .output()
        .map_err(|e| format!("查询远端显示器列表失败：{e}"))?;
    if !out.status.success() {
        return Err("无法访问远端伴随服务 /v1/displays。".into());
    }
    let val: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    let items = val
        .get("displays")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| serde_json::from_value::<CompanionDisplayItem>(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    Ok(items)
}

pub fn request_companion_lease(
    host: &str,
    companion_port: u16,
    display_id: Option<&str>,
) -> Option<String> {
    let url = format!("https://{host}:{companion_port}/v1/displays/select");
    let body = json!({ "displayId": display_id }).to_string();
    let out = Command::new("/usr/bin/curl")
        .args([
            "-sk",
            "--max-time",
            "3",
            "-X",
            "POST",
            "-H",
            "Content-Type: application/json",
            "-d",
            &body,
            &url,
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val: Value = serde_json::from_slice(&out.stdout).ok()?;
    val.get("lease").and_then(Value::as_str).map(ToOwned::to_owned)
}

pub fn sync_companion_clipboard(
    host: &str,
    companion_port: u16,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::io::Write;
    use std::process::Stdio;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let url = format!("https://{host}:{companion_port}/v1/displays/clipboard");
    let post_clipboard = |payload: &Value| -> Option<(u64, String)> {
        let body = payload.to_string();
        let out = Command::new("/usr/bin/curl")
            .args([
                "-sk",
                "--max-time",
                "3",
                "-X",
                "POST",
                "-H",
                "Content-Type: application/json",
                "-d",
                &body,
                &url,
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let val: Value = serde_json::from_slice(&out.stdout).ok()?;
        let seq = val.get("sequence").and_then(Value::as_u64)?;
        let text = val
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        Some((seq, text))
    };

    let read_local = || -> Option<String> {
        let out = Command::new("/usr/bin/pbpaste").output().ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8(out.stdout).ok()?;
        if text.len() > 256 * 1024 {
            return None;
        }
        Some(text)
    };

    let write_local = |text: &str| {
        if let Ok(mut child) = Command::new("/usr/bin/pbcopy")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            let _ = child.wait();
        }
    };

    let mut last_local = read_local();
    let mut last_remote_seq = post_clipboard(&json!({})).map(|(seq, _)| seq);

    while !cancel.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(450));
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let current_local = read_local();
        if let Some(ref local_text) = current_local {
            if !local_text.is_empty() && last_local.as_ref() != Some(local_text) {
                if let Some((seq, _)) = post_clipboard(&json!({ "text": local_text })) {
                    last_local = Some(local_text.clone());
                    last_remote_seq = Some(seq);
                    continue;
                }
            }
        }
        if let Some((seq, remote_text)) = post_clipboard(&json!({})) {
            let changed = last_remote_seq.map_or(true, |prev| seq != prev);
            if changed && !remote_text.is_empty() && last_local.as_ref() != Some(&remote_text) {
                write_local(&remote_text);
                last_local = Some(remote_text);
            }
            last_remote_seq = Some(seq);
        }
    }
}
