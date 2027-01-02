#![cfg(target_os = "macos")]

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDisplayItem {
    #[serde(default, alias = "deviceId")]
    pub id: String,
    #[serde(default, alias = "friendlyName")]
    pub name: String,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub refresh_rate: u32,
    #[serde(default, alias = "virtual")]
    pub is_virtual: bool,
    #[serde(default, alias = "primary")]
    pub is_primary: bool,
    #[serde(default, alias = "selected")]
    pub is_selected: bool,
}

pub struct LiveStreamIpc {
    socket_path: PathBuf,
    stop: Arc<AtomicBool>,
    writer: Arc<Mutex<Option<UnixStream>>>,
    handle: Option<JoinHandle<()>>,
}

impl LiveStreamIpc {
    pub fn start(
        on_telemetry: impl Fn(String) + Send + 'static,
    ) -> Option<Self> {
        let dir = std::env::temp_dir().join(format!("pl-ipc-{}", &Uuid::new_v4().simple().to_string()[..12]));
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .ok()?;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(&dir).ok()?;
        let sock_path = dir.join("s.sock");
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
        }
        let _ = listener.set_nonblocking(true);

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let writer: Arc<Mutex<Option<UnixStream>>> = Arc::new(Mutex::new(None));
        let writer_bg = Arc::clone(&writer);
        let sock_clone = sock_path.clone();
        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Ok(cloned) = stream.try_clone() {
                            let _ = cloned.set_write_timeout(Some(Duration::from_secs(2)));
                            if let Ok(mut w) = writer_bg.lock() {
                                *w = Some(cloned);
                            }
                        }
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        let reader = BufReader::new(stream);
                        for line in reader.lines() {
                            if stop_bg.load(Ordering::Relaxed) {
                                break;
                            }
                            match line {
                                Ok(text) => {
                                    if !text.trim().is_empty() {
                                        on_telemetry(text);
                                    }
                                }
                                Err(ref e)
                                    if e.kind() == std::io::ErrorKind::WouldBlock
                                        || e.kind() == std::io::ErrorKind::TimedOut =>
                                {
                                    continue;
                                }
                                Err(_) => break,
                            }
                        }
                        if let Ok(mut w) = writer_bg.lock() {
                            *w = None;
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
            writer,
            handle: Some(handle),
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn command_sender(&self) -> LiveStreamIpcSender {
        LiveStreamIpcSender {
            stop: Arc::clone(&self.stop),
            writer: Arc::clone(&self.writer),
        }
    }

    pub fn send_command(&self, payload: &Value) -> Result<(), String> {
        self.command_sender().send_command(payload)
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut w) = self.writer.lock() {
            *w = None;
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[derive(Clone)]
pub struct LiveStreamIpcSender {
    stop: Arc<AtomicBool>,
    writer: Arc<Mutex<Option<UnixStream>>>,
}

impl LiveStreamIpcSender {
    pub fn is_connected(&self) -> bool {
        !self.stop.load(Ordering::Relaxed)
            && self.writer.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    pub fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    pub fn send_command(&self, payload: &Value) -> Result<(), String> {
        let mut guard = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let Some(ref mut stream) = *guard else {
            return Err("实时串流 IPC 尚未连接。".into());
        };
        let mut bytes = serde_json::to_vec(payload)
            .map_err(|e| format!("序列化 IPC 指令失败：{e}"))?;
        bytes.push(b'\n');
        stream
            .write_all(&bytes)
            .and_then(|_| stream.flush())
            .map_err(|e| format!("发送 IPC 指令失败：{e}"))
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

fn format_authority_host_port(host: &str, port: u16) -> String {
    let bare = host.trim().trim_matches(['[', ']']);
    if bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

pub fn read_companion_fingerprint_tcp(host: &str, port: u16) -> Result<String, String> {
    let authority = format_authority_host_port(host, port);
    let addr: SocketAddr = authority
        .to_socket_addrs()
        .ok()
        .and_then(|mut it| it.next())
        .ok_or_else(|| format!("无法解析伴随服务地址 {authority}"))?;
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

pub fn build_stream_list_args_and_env(
    target: &str,
    host_pin: Option<&str>,
    host_id: Option<&str>,
) -> (Vec<String>, Vec<(&'static str, String)>) {
    let mut args = vec!["list".to_owned(), target.to_owned()];
    let mut envs = vec![("PIULINK_QT_HEADLESS", "1".to_owned())];
    if let Some(pin) = host_pin
        .map(str::trim)
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        let upper = pin.to_ascii_uppercase();
        args.push("--host-pin".to_owned());
        args.push(upper.clone());
        envs.push(("PIULINK_HOST_PIN", upper));
    }
    if let Some(id) = host_id.map(str::trim).filter(|s| !s.is_empty()) {
        envs.push(("PIULINK_HOST_ID", id.to_owned()));
    }
    (args, envs)
}

pub fn fetch_applist_via_stream(stream_bin: &Path, target: &str) -> Result<Vec<String>, String> {
    fetch_applist_via_stream_pinned(stream_bin, target, None, None)
}

pub fn fetch_applist_via_stream_pinned(
    stream_bin: &Path,
    target: &str,
    host_pin: Option<&str>,
    host_id: Option<&str>,
) -> Result<Vec<String>, String> {
    let active = if host_pin.is_none() || host_id.is_none() {
        active_p2p_host_pin(target)
    } else {
        None
    };
    let effective_pin = host_pin
        .map(ToOwned::to_owned)
        .or_else(|| active.as_ref().map(|(pin, _)| pin.clone()));
    let effective_id = host_id
        .map(ToOwned::to_owned)
        .or_else(|| active.as_ref().map(|(_, id)| id.clone()));
    let (args, envs) = build_stream_list_args_and_env(
        target,
        effective_pin.as_deref(),
        effective_id.as_deref(),
    );
    let mut cmd = Command::new(stream_bin);
    cmd.args(&args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("读取应用列表失败：{e}"))?;
    if !out.status.success() {
        return Err(format!("获取主机应用列表失败。{PAIRING_GUIDANCE}"));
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedClientInvite {
    pub service_base: String,
    pub room: String,
    pub host_id: String,
    pub host_key: Option<String>,
    pub access_secret: Option<String>,
    pub local_hints: Vec<(String, u16)>,
}

const DEFAULT_GAMESTREAM_HTTP_PORT: u16 = 48989;
const TUNNEL_TCP_PORTS: [u16; 5] = [48984, 48989, 49010, 48011, 48012];
const TUNNEL_UDP_PORTS: [u16; 4] = [48998, 48999, 49000, 49010];

fn parse_local_invite_hint(hint: &str) -> Result<(String, u16), String> {
    if hint.is_empty() || hint.contains('%') {
        return Err("邀请链接中的本地地址提示无效。".into());
    }
    let (ip, port) = match hint.parse::<IpAddr>() {
        Ok(ip) => (ip, DEFAULT_GAMESTREAM_HTTP_PORT),
        Err(_) => {
            let sa: SocketAddr = hint
                .parse()
                .map_err(|_| "邀请链接中的本地地址提示无效。".to_owned())?;
            if !(1024..=65514).contains(&sa.port()) {
                return Err("邀请链接中的本地端口提示超出范围。".into());
            }
            (sa.ip(), sa.port())
        }
    };
    let is_local = match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private() || (o[0] == 100 && (64..=127).contains(&o[1]))
        }
        IpAddr::V6(v6) => v6.to_ipv4_mapped().is_none() && (v6.segments()[0] & 0xfe00) == 0xfc00,
    };
    if !is_local {
        return Err("邀请链接中的本地地址提示不是局域网地址。".into());
    }
    Ok((ip.to_string(), port))
}

pub fn parse_client_invite_url(link: &str) -> Result<ParsedClientInvite, String> {
    let trimmed = link.trim();
    let (prefix, fragment) = trimmed
        .split_once("join#")
        .or_else(|| trimmed.split_once('#'))
        .ok_or_else(|| "邀请链接格式无效。".to_owned())?;
    let service_base = crate::state::normalize_rendezvous_server(prefix)
        .ok_or_else(|| "邀请链接必须使用有效的 HTTPS 服务地址。".to_owned())?;
    let parts: Vec<&str> = fragment.splitn(5, '.').collect();
    if parts.len() != 2 && parts.len() != 5 {
        return Err("邀请链接格式无效。".into());
    }
    let room = parts[0].trim();
    if room.len() != 64
        || !room
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("邀请链接房间凭据无效。".into());
    }
    let host_uuid =
        Uuid::parse_str(parts[1].trim()).map_err(|_| "邀请链接主机标识无效。".to_owned())?;
    let host_id = host_uuid.hyphenated().to_string();
    if parts.len() == 2 {
        return Ok(ParsedClientInvite {
            service_base,
            room: room.to_owned(),
            host_id,
            host_key: None,
            access_secret: None,
            local_hints: Vec::new(),
        });
    }
    let valid_hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if !valid_hex64(parts[2]) || !valid_hex64(parts[3]) || parts[4].len() > 192 {
        return Err("邀请链接安全指纹或凭据无效。".into());
    }
    let mut local_hints = Vec::new();
    if !parts[4].is_empty() {
        for (idx, raw_hint) in parts[4].split('~').enumerate() {
            if idx >= 4 {
                return Err("邀请链接地址提示过多。".into());
            }
            if !raw_hint.is_empty() {
                local_hints.push(parse_local_invite_hint(raw_hint)?);
            }
        }
    }
    Ok(ParsedClientInvite {
        service_base,
        room: room.to_owned(),
        host_id,
        host_key: Some(parts[2].to_ascii_uppercase()),
        access_secret: Some(parts[3].to_ascii_uppercase()),
        local_hints,
    })
}

fn is_usable_resolved_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            let is_clash_fake = a == 198 && (b == 18 || b == 19);
            !is_clash_fake
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_multicast()
                && !v4.is_unspecified()
                && !v4.is_broadcast()
                && a > 0
                && a < 224
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_usable_resolved_ip(IpAddr::V4(v4));
            }
            !v6.is_loopback()
                && !v6.is_unspecified()
                && !v6.is_multicast()
                && (v6.segments()[0] & 0xffc0) != 0xfe80
        }
    }
}

fn parse_http_month(name: &str) -> Option<i64> {
    if name.eq_ignore_ascii_case("Jan") {
        Some(1)
    } else if name.eq_ignore_ascii_case("Feb") {
        Some(2)
    } else if name.eq_ignore_ascii_case("Mar") {
        Some(3)
    } else if name.eq_ignore_ascii_case("Apr") {
        Some(4)
    } else if name.eq_ignore_ascii_case("May") {
        Some(5)
    } else if name.eq_ignore_ascii_case("Jun") {
        Some(6)
    } else if name.eq_ignore_ascii_case("Jul") {
        Some(7)
    } else if name.eq_ignore_ascii_case("Aug") {
        Some(8)
    } else if name.eq_ignore_ascii_case("Sep") {
        Some(9)
    } else if name.eq_ignore_ascii_case("Oct") {
        Some(10)
    } else if name.eq_ignore_ascii_case("Nov") {
        Some(11)
    } else if name.eq_ignore_ascii_case("Dec") {
        Some(12)
    } else {
        None
    }
}

fn days_in_http_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 0,
    }
}

fn parse_http_date_unix(value: &str) -> Option<i64> {
    let parts: Vec<&str> = value.trim().split_whitespace().collect();
    let (day, month, year, hms_str) = match parts.as_slice() {
        [wkday, d, m, y, hms, tz] if wkday.ends_with(',') && tz.eq_ignore_ascii_case("GMT") => {
            (d.parse::<i64>().ok()?, parse_http_month(m)?, y.parse::<i64>().ok()?, *hms)
        }
        [wkday, dmy, hms, tz] if wkday.ends_with(',') && tz.eq_ignore_ascii_case("GMT") => {
            let mut segs = dmy.split('-');
            let d: i64 = segs.next()?.parse().ok()?;
            let m = parse_http_month(segs.next()?)?;
            let y_raw = segs.next()?;
            if segs.next().is_some() {
                return None;
            }
            let y: i64 = if y_raw.len() == 2 {
                let yy: i64 = y_raw.parse().ok()?;
                if yy < 70 { 2000 + yy } else { 1900 + yy }
            } else {
                y_raw.parse().ok()?
            };
            (d, m, y, *hms)
        }
        [wkday, m, d, hms, y] if !wkday.ends_with(',') => {
            (d.parse::<i64>().ok()?, parse_http_month(m)?, y.parse::<i64>().ok()?, *hms)
        }
        _ => return None,
    };
    let mut hms = hms_str.split(':');
    let hour: i64 = hms.next()?.parse().ok()?;
    let min: i64 = hms.next()?.parse().ok()?;
    let sec: i64 = hms.next()?.parse().ok()?;
    if hms.next().is_some()
        || !(1970..=9999).contains(&year)
        || !(1..=days_in_http_month(year, month)).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&min)
        || !(0..=60).contains(&sec)
    {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3_600 + min * 60 + sec)
}

fn anchored_unix_secs(server_clock: Option<(i64, Instant)>) -> Result<i64, String> {
    if let Some((unix_sec, captured)) = server_clock {
        return Ok(unix_sec.saturating_add(captured.elapsed().as_secs() as i64));
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .map_err(|_| "本机系统时间无效，无法签署直连请求。".to_owned())
}

fn escape_curl_config_value(value: &str) -> Option<String> {
    if value.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
        return None;
    }
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    Some(out)
}

/// Splits raw `curl -i` output (before `\n__STATUS:`) into `(body, parsed_date_unix)`,
/// skipping any intermediate `HTTP/1.x 100 Continue` or proxy `200 Connection established` blocks.
fn split_curl_http_response(raw_with_headers: &str) -> (&str, Option<i64>) {
    let mut rest = raw_with_headers;
    let mut last_headers: Option<&str> = None;
    while rest.starts_with("HTTP/") {
        if let Some(pos) = rest.find("\r\n\r\n") {
            last_headers = Some(&rest[..pos]);
            rest = &rest[pos + 4..];
        } else if let Some(pos) = rest.find("\n\n") {
            last_headers = Some(&rest[..pos]);
            rest = &rest[pos + 2..];
        } else {
            break;
        }
    }
    let server_date = last_headers.and_then(|hdrs| {
        hdrs.lines().find_map(|line| {
            let (k, v) = line.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("date")
                .then(|| parse_http_date_unix(v.trim()))
                .flatten()
        })
    });
    (rest, server_date)
}

struct CurlResponse {
    status: u16,
    body: String,
    server_date: Option<i64>,
}

// Keep access permits, clipboard text, invitation data and paths out of argv.
fn curl_with_stdin(cmd: &mut Command, bytes: &[u8]) -> std::io::Result<std::process::Output> {
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    if let Some(mut pipe) = child.stdin.take() {
        if let Err(err) = pipe.write_all(bytes) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(err);
        }
    }
    child.wait_with_output()
}

fn curl_post_rendezvous(
    url: &str,
    bearer_room: Option<&str>,
    json_body: Option<&str>,
    max_time_secs: u64,
) -> Result<CurlResponse, String> {
    let mut cmd = Command::new("/usr/bin/curl");
    cmd.args([
        "-sS",
        "-g",
        "-i",
        "--http1.1",
        "--connect-timeout",
        "4",
        "--max-time",
        &max_time_secs.to_string(),
        "-X",
        "POST",
    ]);
    let mut config = String::new();
    if let Some(room) = bearer_room {
        let escaped = escape_curl_config_value(room)
            .ok_or_else(|| "邀请凭据包含非法字符。".to_owned())?;
        config.push_str(&format!("header = \"Authorization: Bearer {escaped}\"\n"));
    }
    if let Some(body) = json_body {
        let escaped = escape_curl_config_value(body)
            .ok_or_else(|| "邀请请求格式无效。".to_owned())?;
        config.push_str(&format!("data-binary = \"{escaped}\"\n"));
        cmd.args(["-H", "Content-Type: application/json"]);
    } else {
        cmd.args(["-H", "Content-Length: 0"]);
    }
    cmd.args(["--config", "-", "-w", "\n__STATUS:%{http_code}", url]);
    let out = curl_with_stdin(&mut cmd, config.as_bytes())
        .map_err(|e| format!("请求 {url} 失败：{e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(format!("请求 {url} 失败：{err}"));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (raw_part, status_part) = text
        .rsplit_once("\n__STATUS:")
        .ok_or_else(|| format!("解析 {url} 响应状态失败"))?;
    let status = status_part
        .trim()
        .parse::<u16>()
        .map_err(|_| format!("解析 {url} HTTP 状态码失败"))?;
    let (body_slice, server_date) = split_curl_http_response(raw_part);
    Ok(CurlResponse {
        status,
        body: body_slice.to_owned(),
        server_date,
    })
}

fn map_rendezvous_http_error(code: u16) -> (u8, String) {
    match code {
        401 => (
            3,
            "邀请凭据被拒绝（HTTP 401）。请在被控电脑重新复制邀请链接。".into(),
        ),
        403 => (
            3,
            "主机的公网入口未开启（HTTP 403）。请在被控电脑开启「允许公网直连」，或在同一局域网重试。"
                .into(),
        ),
        404 => (
            2,
            "邀请已关闭、已过期或主机离线（HTTP 404）。请在被控电脑检查邀请状态。".into(),
        ),
        429 => (2, "主机正在建立其他直连（HTTP 429），请稍后重试。".into()),
        other => (
            1,
            format!("邀请服务暂时无法处理这次跨网连接（HTTP {other}）。请稍后再试。"),
        ),
    }
}

fn record_prioritized_error(best: &mut Option<(u8, String)>, next: (u8, String)) {
    if best.as_ref().is_none_or(|(prio, _)| next.0 > *prio) {
        *best = Some(next);
    }
}

/// Concurrently races `POST {base}v1/resolve` (with `Authorization: Bearer <room>` and empty body)
/// across all candidate rendezvous servers and returns the first server that succeeds.
pub fn resolve_p2p_invite_client(
    _direct_bin: &Path,
    candidate_servers: Vec<String>,
    room: &str,
    host_id: &str,
) -> Result<ResolvedP2pInvite, String> {
    let servers = crate::state::normalize_rendezvous_server_list(&candidate_servers);
    let room_trimmed = room.trim().to_owned();
    let expected_host_id = host_id.trim().to_owned();
    let (tx, rx) = mpsc::channel::<Result<ResolvedP2pInvite, (u8, String)>>();
    let total = servers.len();

    for base in servers {
        let tx_clone = tx.clone();
        let room_clone = room_trimmed.clone();
        let host_clone = expected_host_id.clone();
        thread::spawn(move || {
            let url = format!("{base}v1/resolve");
            let res = match curl_post_rendezvous(&url, Some(&room_clone), None, 5) {
                Ok(resp) if (200..300).contains(&resp.status) => {
                    let val: Value = serde_json::from_str(&resp.body).unwrap_or(Value::Null);
                    let got_host = val.get("hostId").and_then(Value::as_str).unwrap_or("");
                    if !host_clone.is_empty()
                        && !got_host.is_empty()
                        && !got_host.eq_ignore_ascii_case(&host_clone)
                    {
                        Err((2, "邀请链接主机标识与登记记录不一致。".into()))
                    } else {
                        let addrs: Vec<String> = val
                            .get("addresses")
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(Value::as_str)
                                    .filter(|s| {
                                        s.parse::<IpAddr>()
                                            .is_ok_and(is_usable_resolved_ip)
                                    })
                                    .map(ToOwned::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default();
                        Ok(ResolvedP2pInvite {
                            service_base: base,
                            addresses: addrs,
                        })
                    }
                }
                Ok(resp) => Err(map_rendezvous_http_error(resp.status)),
                Err(e) => Err((0, e)),
            };
            let _ = tx_clone.send(res);
        });
    }
    drop(tx);

    let mut fallback_ok: Option<ResolvedP2pInvite> = None;
    let mut best_err: Option<(u8, String)> = None;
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
            Ok(Err(err)) => record_prioritized_error(&mut best_err, err),
            Err(_) => break,
        }
    }
    if let Some(ok) = fallback_ok {
        Ok(ok)
    } else {
        Err(best_err
            .map(|(_, msg)| msg)
            .unwrap_or_else(|| "所有打洞服务器均未响应。".into()))
    }
}

/// Concurrently races `v2/open` across all candidate rendezvous servers and returns the
/// first `(service_base, response_json)` that succeeds immediately.
pub fn race_p2p_open_client(
    candidate_servers: Vec<String>,
    open_payload: &Value,
) -> Result<(String, Value), String> {
    race_p2p_open_client_with_room(candidate_servers, None, open_payload)
}

fn race_p2p_open_client_with_room(
    candidate_servers: Vec<String>,
    bearer_room: Option<&str>,
    open_payload: &Value,
) -> Result<(String, Value), String> {
    let servers = crate::state::normalize_rendezvous_server_list(&candidate_servers);
    let body = serde_json::to_string(open_payload)
        .map_err(|e| format!("序列化 P2P open 请求失败：{e}"))?;
    let room_opt = bearer_room.map(ToOwned::to_owned);
    let (tx, rx) = mpsc::channel::<Result<(String, Value), (u8, String)>>();
    let total = servers.len();

    for base in servers {
        let tx_clone = tx.clone();
        let body_clone = body.clone();
        let room_clone = room_opt.clone();
        thread::spawn(move || {
            let url = format!("{base}v2/open");
            let mut last_res = Err((0, "所有打洞服务器 v2/open 均失败。".to_owned()));
            for retry_429 in 0..=2u64 {
                match curl_post_rendezvous(&url, room_clone.as_deref(), Some(&body_clone), 8) {
                    Ok(resp) if (200..300).contains(&resp.status) => {
                        last_res = match serde_json::from_str::<Value>(&resp.body) {
                            Ok(val) => Ok((base.clone(), val)),
                            Err(e) => Err((1, format!("解析 P2P open 响应失败 ({url})：{e}"))),
                        };
                        break;
                    }
                    Ok(resp) if resp.status == 429 && retry_429 < 2 => {
                        last_res = Err(map_rendezvous_http_error(resp.status));
                        thread::sleep(Duration::from_millis(600 * (retry_429 + 1)));
                        continue;
                    }
                    Ok(resp) => {
                        last_res = Err(map_rendezvous_http_error(resp.status));
                        break;
                    }
                    Err(e) => {
                        last_res = Err((0, e));
                        break;
                    }
                }
            }
            let _ = tx_clone.send(last_res);
        });
    }
    drop(tx);

    let mut best_err: Option<(u8, String)> = None;
    for _ in 0..total {
        match rx.recv() {
            Ok(Ok(winner)) => return Ok(winner),
            Ok(Err(err)) => record_prioritized_error(&mut best_err, err),
            Err(_) => break,
        }
    }
    Err(best_err
        .map(|(_, msg)| msg)
        .unwrap_or_else(|| "所有打洞服务器 v2/open 均失败。".into()))
}

/// Races `v2/open` across all candidate servers and spawns `piulink-direct` against
/// whichever server succeeds first.
pub fn spawn_p2p_client_tunnel_race(
    direct_bin: &Path,
    candidate_servers: Vec<String>,
    open_payload: &Value,
    transport_key: &str,
) -> Result<(String, Child, u16), String> {
    let fallback_offer_id = open_payload
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("");
    let (winning_base, resp) = race_p2p_open_client(candidate_servers, open_payload)?;
    let lease_id = resp
        .get("leaseId")
        .or_else(|| resp.get("id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| (!fallback_offer_id.is_empty()).then_some(fallback_offer_id))
        .ok_or_else(|| "打洞响应缺少 leaseId。".to_owned())?;
    let ticket = resp
        .get("ticket")
        .and_then(Value::as_str)
        .ok_or_else(|| "打洞响应缺少 ticket。".to_owned())?;
    let (child, local_port) =
        spawn_p2p_client_tunnel(direct_bin, &winning_base, lease_id, ticket, transport_key)?;
    Ok((winning_base, child, local_port))
}

fn can_bind_all_tunnel_ports(ip: IpAddr) -> bool {
    let mut tcp_guards = Vec::with_capacity(TUNNEL_TCP_PORTS.len());
    for &port in &TUNNEL_TCP_PORTS {
        let Ok(l) = TcpListener::bind(SocketAddr::new(ip, port)) else {
            return false;
        };
        tcp_guards.push(l);
    }
    let mut udp_guards = Vec::with_capacity(TUNNEL_UDP_PORTS.len());
    for &port in &TUNNEL_UDP_PORTS {
        let Ok(u) = UdpSocket::bind(SocketAddr::new(ip, port)) else {
            return false;
        };
        udp_guards.push(u);
    }
    drop(udp_guards);
    drop(tcp_guards);
    true
}

fn hashed_loopback_alias(host_id: &str) -> Ipv4Addr {
    let mut h1: u32 = 0x811c_9dc5;
    for &b in host_id.as_bytes() {
        h1 ^= u32::from(b);
        h1 = h1.wrapping_mul(0x0100_0193);
    }
    let o1 = 1 + ((h1 & 0xff) as u8 % 254);
    let o2 = ((h1 >> 8) & 0xff) as u8;
    let o3 = 1 + (((h1 >> 16) & 0xff) as u8 % 254);
    Ipv4Addr::new(127, o1, o2, o3)
}

fn pick_non_colliding_loopback_host(host_id: &str) -> String {
    let alias = IpAddr::V4(hashed_loopback_alias(host_id));
    if can_bind_all_tunnel_ports(alias) {
        return alias.to_string();
    }
    let v4_lo = IpAddr::V4(Ipv4Addr::LOCALHOST);
    if can_bind_all_tunnel_ports(v4_lo) {
        return v4_lo.to_string();
    }
    let v6_lo = IpAddr::V6(Ipv6Addr::LOCALHOST);
    if can_bind_all_tunnel_ports(v6_lo) {
        return v6_lo.to_string();
    }
    v4_lo.to_string()
}

struct SpawnedDirectTunnel {
    listen_host: String,
    companion_port: u16,
    child: Child,
    stdin: ChildStdin,
}

fn direct_ready_endpoint(event: &Value, requested: &str) -> Result<(String, u16), String> {
    // Legacy helpers do not publish the bound address. Never accept a non-loopback
    // destination or an invalid port from a ready message.
    let ip = match event.get("listenHost") {
        Some(value) => value.as_str(),
        None => Some(requested),
    }
    .and_then(|host| host.parse::<IpAddr>().ok())
    .filter(IpAddr::is_loopback)
    .ok_or("隧道未返回有效的回环地址。")?;
    let port = match event.get("companionPort") {
        Some(value) => value.as_u64().and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p != 0).ok_or("隧道未返回有效的伴随端口。")?,
        None => 48011,
    };
    Ok((ip.to_string(), port))
}

#[test]
fn tunnel_ready_uses_bound_loopback_and_rejects_remote_targets() {
    let read = |event| direct_ready_endpoint(&event, "127.0.0.1");
    assert_eq!(read(json!({})).unwrap(), ("127.0.0.1".to_owned(), 48011));
    assert_eq!(read(json!({"listenHost":"127.7.8.9","companionPort":53002})).unwrap(),
        ("127.7.8.9".to_owned(), 53002));
    assert_eq!(read(json!({"listenHost":"::1"})).unwrap(), ("::1".to_owned(), 48011));
    for invalid in [json!({"listenHost":"192.0.2.1"}), json!({"listenHost":"127.invalid"}),
        json!({"companionPort":0}), json!({"companionPort":65536}), json!({"companionPort":true})] {
        assert!(read(invalid).is_err());
    }
}

fn spawn_and_wait_direct_tunnel(
    direct_bin: &Path,
    listen_host: &str,
    service_base: &str,
    lease_id: &str,
    ticket: &str,
    transport_key: &str,
) -> Result<SpawnedDirectTunnel, String> {
    let cfg = json!({
        "role": "source",
        "clientId": "source",
        "listenHost": listen_host,
        "forwardHost": "127.0.0.1",
        "ephemeralFilePort": true,
        "reverseFileTransfer": true,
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
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动 P2P 客户端隧道失败：{e}"))?;
    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("无法打开 piulink-direct 标准输入管道。".into());
    };
    let Some(stdout) = child.stdout.take() else {
        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
        return Err("无法打开 piulink-direct 标准输出管道。".into());
    };
    if writeln!(stdin, "{cfg}").is_err() || stdin.flush().is_err() {
        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
        return Err("向 piulink-direct 写入隧道配置失败。".into());
    }

    let requested = listen_host.to_owned();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(String, u16), String>>(1);
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut signaled = false;
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) => {
                    if !signaled {
                        let _ = ready_tx.send(Err("P2P 隧道进程提前退出。".into()));
                    }
                    break;
                }
                Ok(_) => {
                    if signaled {
                        // Continue draining periodic `{"type":"stats",...}` events until EOF
                        // so piulink-direct never blocks or hits EPIPE on stdout.
                        continue;
                    }
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(ev) = serde_json::from_str::<Value>(trimmed) {
                        match ev.get("type").and_then(Value::as_str) {
                            Some("ready") => {
                                signaled = true;
                                let _ = ready_tx.send(direct_ready_endpoint(&ev, &requested));
                            }
                            Some("error") => {
                                signaled = true;
                                let detail = ev
                                    .get("message")
                                    .or_else(|| ev.get("reason"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("unknown");
                                let _ = ready_tx.send(Err(detail.to_owned()));
                            }
                            _ => {}
                        }
                    }
                }
                Err(e) => {
                    if !signaled {
                        let _ = ready_tx.send(Err(format!("读取 P2P 隧道输出失败：{e}")));
                    }
                    break;
                }
            }
        }
    });

    match ready_rx.recv_timeout(Duration::from_secs(33)) {
        Ok(Ok((listen_host, companion_port))) => Ok(SpawnedDirectTunnel {
            listen_host,
            companion_port,
            child,
            stdin,
        }),
        Ok(Err(err)) => {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            Err(err)
        }
        Err(_) => {
            drop(stdin);
            let _ = child.kill();
            let _ = child.wait();
            Err("P2P 打洞等待超时。".into())
        }
    }
}

pub fn spawn_p2p_client_tunnel(
    direct_bin: &Path,
    service_base: &str,
    lease_id: &str,
    ticket: &str,
    transport_key: &str,
) -> Result<(Child, u16), String> {
    let listen_host = pick_non_colliding_loopback_host(lease_id);
    let mut spawned = spawn_and_wait_direct_tunnel(
        direct_bin,
        &listen_host,
        service_base,
        lease_id,
        ticket,
        transport_key,
    )?;
    // Re-attach stdin to Child so callers holding only `Child` do not trigger EOF cancellation.
    spawned.child.stdin = Some(spawned.stdin);
    Ok((spawned.child, DEFAULT_GAMESTREAM_HTTP_PORT))
}

struct ActiveClientTunnel {
    invite_key: String,
    host_id: String,
    host_pin: String,
    listen_host: String,
    companion_port: u16,
    target_endpoint: String,
    child: Child,
    stdin: Option<ChildStdin>,
}

impl ActiveClientTunnel {
    fn is_live(&mut self) -> bool {
        if !matches!(self.child.try_wait(), Ok(None)) {
            return false;
        }
        let authority = format_authority_host_port(&self.listen_host, DEFAULT_GAMESTREAM_HTTP_PORT);
        authority
            .to_socket_addrs()
            .ok()
            .and_then(|mut it| it.next())
            .is_some_and(|addr| TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok())
    }

    fn shutdown(&mut self) {
        let _ = self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ActiveClientTunnel {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Default)]
struct ClientInviteState {
    active_tunnel: Option<ActiveClientTunnel>,
    recent_failure: Option<(String, Instant, String)>,
}

fn client_invite_state() -> &'static Mutex<ClientInviteState> {
    static STATE: OnceLock<Mutex<ClientInviteState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(ClientInviteState::default()))
}

pub fn active_p2p_host_pin(target_or_host: &str) -> Option<(String, String)> {
    let candidate = target_or_host.trim();
    let candidate_host = candidate.trim_matches(['[', ']']);
    let mut guard = client_invite_state().lock().ok()?;
    let active = guard.active_tunnel.as_mut()?;
    if (active.target_endpoint.eq_ignore_ascii_case(candidate)
        || active.listen_host.eq_ignore_ascii_case(candidate_host))
        && !active.host_pin.is_empty()
    {
        return Some((active.host_pin.clone(), active.host_id.clone()));
    }
    None
}

pub fn active_p2p_companion_port(target_or_host: &str) -> Option<u16> {
    let candidate = target_or_host.trim();
    let candidate_host = candidate.trim_matches(['[', ']']);
    let mut guard = client_invite_state().lock().ok()?;
    let active = guard.active_tunnel.as_mut()?;
    if active.target_endpoint.eq_ignore_ascii_case(candidate)
        || active.listen_host.eq_ignore_ascii_case(candidate_host)
    {
        return Some(active.companion_port);
    }
    None
}

pub fn stop_active_p2p_client_tunnel() {
    if let Ok(mut guard) = client_invite_state().lock() {
        if let Some(mut old) = guard.active_tunnel.take() {
            old.shutdown();
        }
        guard.recent_failure = None;
    }
}

pub fn stop_active_p2p_client_tunnel_unless(keep_invite_url: Option<&str>) {
    let keep_key = keep_invite_url
        .and_then(|u| parse_client_invite_url(u).ok())
        .map(|inv| format!("{}.{}", inv.room, inv.host_id));
    if let Ok(mut guard) = client_invite_state().lock() {
        let should_keep = match (&guard.active_tunnel, &keep_key) {
            (Some(active), Some(k)) => &active.invite_key == k,
            _ => false,
        };
        if !should_keep {
            if let Some(mut old) = guard.active_tunnel.take() {
                old.shutdown();
            }
        }
    }
}

fn drop_active_tunnel_if_same_or_dead(invite_key: &str) {
    if let Ok(mut guard) = client_invite_state().lock() {
        let should_drop = guard
            .active_tunnel
            .as_mut()
            .is_some_and(|t| t.invite_key == invite_key || !t.is_live());
        if should_drop {
            if let Some(mut old) = guard.active_tunnel.take() {
                old.shutdown();
            }
        }
    }
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn b64_encode_std(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        out.push(TABLE[b0 >> 2] as char);
        out.push(TABLE[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((b1 & 0x0f) << 2) | (b2 >> 6)] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[b2 & 0x3f] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn b64url_nopad(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        out.push(TABLE[b0 >> 2] as char);
        out.push(TABLE[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((b1 & 0x0f) << 2) | (b2 >> 6)] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[b2 & 0x3f] as char);
        }
    }
    out
}

fn b64_decode_bytes(b64: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity((b64.len() * 3) / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in b64.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

fn constant_time_eq_ascii(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let mut diff = ab.len() ^ bb.len();
    for i in 0..ab.len().max(bb.len()) {
        diff |= usize::from(*ab.get(i).unwrap_or(&0) ^ *bb.get(i).unwrap_or(&0));
    }
    diff == 0
}

fn openssl_sha256_upper(data: &[u8]) -> Option<String> {
    let mut child = Command::new("/usr/bin/openssl")
        .args(["dgst", "-sha256", "-binary"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(data).ok()?;
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() || out.stdout.len() != 32 {
        return None;
    }
    let mut hex = String::with_capacity(64);
    for b in out.stdout {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02X}");
    }
    Some(hex)
}

fn ensure_client_rsa_identity(stream_bin: Option<&Path>) -> Result<(String, PathBuf), String> {
    let dir = crate::mac_runtime::app_support_dir().join("client-identity");
    let cert_path = dir.join("client.crt");
    let key_path = dir.join("client.key");
    if !cert_path.is_file() || !key_path.is_file() {
        if let Some(bin) = stream_bin.filter(|p| p.exists()) {
            let _ = run_stream_access_init(bin);
        }
    }
    if !cert_path.is_file() || !key_path.is_file() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&dir)
                .map_err(|e| format!("创建客户端身份目录失败：{e}"))?;
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
        #[cfg(not(unix))]
        fs::create_dir_all(&dir)
            .map_err(|e| format!("创建客户端身份目录失败：{e}"))?;
        let generated = piulink_client_core::generate_client_identity(None, None)?;
        fs::write(&cert_path, &generated.cert_pem)
            .map_err(|e| format!("写入客户端证书失败：{e}"))?;
        let mut key_opts = fs::OpenOptions::new();
        key_opts.create(true).write(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            key_opts.mode(0o600);
        }
        let mut key_file = key_opts
            .open(&key_path)
            .map_err(|e| format!("创建客户端私钥文件失败：{e}"))?;
        key_file
            .write_all(generated.pkcs8_pem.as_slice())
            .map_err(|e| format!("写入客户端私钥失败：{e}"))?;
        key_file
            .sync_all()
            .map_err(|e| format!("落盘客户端私钥失败：{e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600));
        }
    }
    let pem = fs::read_to_string(&cert_path)
        .map_err(|e| format!("读取客户端证书失败：{e}"))?;
    let mut cert_b64 = String::new();
    let mut inside = false;
    for line in pem.lines() {
        let t = line.trim();
        if t == "-----BEGIN CERTIFICATE-----" {
            inside = true;
            continue;
        }
        if t == "-----END CERTIFICATE-----" {
            break;
        }
        if inside {
            cert_b64.push_str(t);
        }
    }
    if cert_b64.is_empty() || b64_decode_bytes(&cert_b64).is_none() {
        return Err("本机客户端串流证书格式无效。".into());
    }
    Ok((cert_b64, key_path))
}

fn validate_host_cert_and_extract_pubkey(
    temp_dir: &Path,
    cert_b64: &str,
    expected_host_key: Option<&str>,
) -> Result<(PathBuf, String), String> {
    let cert_der = b64_decode_bytes(cert_b64.trim())
        .filter(|d| !d.is_empty() && d.len() <= 8192)
        .ok_or_else(|| "邀请服务返回的主机证书无效。".to_owned())?;
    let cert_der_path = temp_dir.join("host_cert.der");
    let pub_pem_path = temp_dir.join("host_pub.pem");
    fs::write(&cert_der_path, &cert_der)
        .map_err(|_| "写入临时主机证书失败。".to_owned())?;

    // macOS ships LibreSSL, whose `x509 -pubkey` ignores `-out` and always writes the
    // PEM to stdout. Capture stdout instead of relying on the output file.
    let extracted = Command::new("/usr/bin/openssl")
        .args(["x509", "-inform", "DER", "-in"])
        .arg(&cert_der_path)
        .args(["-pubkey", "-noout"])
        .stdin(Stdio::null())
        .output()
        .map_err(|_| "邀请服务返回的主机证书无法解析。".to_owned())?;
    if !extracted.status.success()
        || !extracted.stdout.starts_with(b"-----BEGIN PUBLIC KEY-----")
        || fs::write(&pub_pem_path, &extracted.stdout).is_err()
    {
        return Err("邀请服务返回的主机证书无法解析。".into());
    }

    let spki_der = Command::new("/usr/bin/openssl")
        .args(["pkey", "-pubin", "-in"])
        .arg(&pub_pem_path)
        .args(["-outform", "DER"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| o.stdout)
        .ok_or_else(|| "提取主机公钥信息失败。".to_owned())?;
    let spki_fp = openssl_sha256_upper(&spki_der)
        .ok_or_else(|| "计算主机公钥指纹失败。".to_owned())?;

    if let Some(expected) = expected_host_key.filter(|s| !s.is_empty()) {
        let expected_upper = expected.to_ascii_uppercase();
        let cert_fp = openssl_sha256_upper(&cert_der).unwrap_or_default();
        if !constant_time_eq_ascii(&spki_fp, &expected_upper)
            && !constant_time_eq_ascii(&cert_fp, &expected_upper)
        {
            return Err("邀请服务返回的主机证书与邀请链接中的主机标识不符。".into());
        }
    }
    Ok((pub_pem_path, spki_fp))
}

fn rsa_oaep_wrap_secret(pub_pem_path: &Path, secret: &[u8; 32]) -> Result<String, String> {
    let mut child = Command::new("/usr/bin/openssl")
        .arg("pkeyutl")
        .arg("-encrypt")
        .arg("-pubin")
        .arg("-inkey")
        .arg(pub_pem_path)
        .args([
            "-pkeyopt",
            "rsa_padding_mode:oaep",
            "-pkeyopt",
            "rsa_oaep_md:sha256",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("调用 OpenSSL 加密会话密钥失败：{e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(secret)
            .map_err(|_| "写入待加密会话密钥失败。".to_owned())?;
    }
    let out = child
        .wait_with_output()
        .map_err(|_| "加密直连会话密钥失败。".to_owned())?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err("无法使用主机证书加密直连会话密钥。".into());
    }
    Ok(b64_encode_std(&out.stdout))
}

fn rsa_pkcs1v15_sign_transcript(key_pem_path: &Path, transcript: &str) -> Result<String, String> {
    let mut child = Command::new("/usr/bin/openssl")
        .args(["dgst", "-sha256", "-sign"])
        .arg(key_pem_path)
        .arg("-binary")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("调用 OpenSSL 签署直连请求失败：{e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(transcript.as_bytes())
            .map_err(|_| "写入待签名直连请求失败。".to_owned())?;
    }
    let out = child
        .wait_with_output()
        .map_err(|_| "签署直连请求失败。".to_owned())?;
    if !out.status.success() || out.stdout.is_empty() {
        return Err("本机客户端私钥无法签署 P2P 直连请求。".into());
    }
    Ok(b64_encode_std(&out.stdout))
}

fn read_random_secret_32() -> Result<[u8; 32], String> {
    let mut buf = [0u8; 32];
    let mut f =
        fs::File::open("/dev/urandom").map_err(|e| format!("打开系统随机数源失败：{e}"))?;
    f.read_exact(&mut buf)
        .map_err(|e| format!("生成直连会话密钥失败：{e}"))?;
    Ok(buf)
}

fn probe_direct_gamestream_host(host: &str, port: u16, expected_host_id: &str) -> bool {
    let authority = format_authority_host_port(host, port);
    if crate::mac_runtime::is_self_host_address(&authority) {
        return false;
    }
    let Some(addr) = authority.to_socket_addrs().ok().and_then(|mut it| it.next()) else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(650)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(750)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let req = format!(
        "GET /serverinfo HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = Vec::with_capacity(8192);
    let _ = stream.take(16384).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or(&text);
    let Some(info) = crate::mac_runtime::parse_serverinfo_xml(body) else {
        return false;
    };
    if info.uniqueid.is_empty() || !info.uniqueid.eq_ignore_ascii_case(expected_host_id) {
        return false;
    }
    if crate::mac_runtime::local_host_uniqueid()
        .as_deref()
        .is_some_and(|local_uid| !local_uid.is_empty() && local_uid.eq_ignore_ascii_case(&info.uniqueid))
    {
        return false;
    }
    true
}

struct IdentityWinner {
    service_base: String,
    cert_b64: String,
    public_direct: Option<String>,
    server_clock: Option<(i64, Instant)>,
}

fn race_v2_identity(candidates: &[String], room: &str) -> Result<IdentityWinner, String> {
    let (tx, rx) = mpsc::channel::<Result<IdentityWinner, (u8, String)>>();
    let total = candidates.len();
    for base in candidates {
        let tx_clone = tx.clone();
        let base_clone = base.clone();
        let room_clone = room.to_owned();
        thread::spawn(move || {
            let url = format!("{base_clone}v2/identity");
            let res = match curl_post_rendezvous(&url, Some(&room_clone), None, 6) {
                Ok(resp) if (200..300).contains(&resp.status) => {
                    let captured = resp.server_date.map(|u| (u, Instant::now()));
                    match serde_json::from_str::<Value>(&resp.body) {
                        Ok(val) => {
                            let cert = val
                                .get("cert")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim()
                                .to_owned();
                            if cert.is_empty() {
                                Err((1, "邀请服务未返回主机证书。".into()))
                            } else {
                                let pd = val
                                    .get("publicDirect")
                                    .and_then(Value::as_str)
                                    .map(ToOwned::to_owned);
                                Ok(IdentityWinner {
                                    service_base: base_clone,
                                    cert_b64: cert,
                                    public_direct: pd,
                                    server_clock: captured,
                                })
                            }
                        }
                        Err(e) => Err((1, format!("解析主机身份响应失败：{e}"))),
                    }
                }
                Ok(resp) => Err(map_rendezvous_http_error(resp.status)),
                Err(e) => Err((0, e)),
            };
            let _ = tx_clone.send(res);
        });
    }
    drop(tx);

    let mut best_err: Option<(u8, String)> = None;
    for _ in 0..total {
        match rx.recv() {
            Ok(Ok(winner)) => return Ok(winner),
            Ok(Err(err)) => record_prioritized_error(&mut best_err, err),
            Err(_) => break,
        }
    }
    Err(best_err
        .map(|(_, msg)| msg)
        .unwrap_or_else(|| "无法访问邀请服务，请检查当前网络后重试。".into()))
}

/// Resolves a PiuLink invite URL on macOS:
/// 1. Reuses an already-live local P2P tunnel for the same invite if active.
/// 2. Probes local hints and `POST {server}v1/resolve` (Bearer `<room>`, empty body) LAN/direct candidates first.
/// 3. Falls back to P2P hole-punching (`v2/identity` capturing HTTP `Date` -> single-server signed `v2/open`
///    with `leaseId = offer.id` and HTTP 400 clock-skew retry -> spawns `piulink-direct` on a non-colliding
///    loopback host and waits for `"ready"`).
pub fn redeem_invite_endpoint(
    invite_url: &str,
    configured_servers: &[String],
    direct_bin: Option<&Path>,
    stream_bin: Option<&Path>,
) -> Result<String, String> {
    let invite = parse_client_invite_url(invite_url)?;
    let invite_key = format!("{}.{}", invite.room, invite.host_id);

    {
        let mut guard = client_invite_state()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut active) = guard.active_tunnel {
            if active.invite_key == invite_key && active.is_live() {
                return Ok(active.target_endpoint.clone());
            }
        }
        if let Some((ref key, when, ref err_msg)) = guard.recent_failure {
            if key == &invite_key && when.elapsed() < Duration::from_millis(1500) {
                return Err(err_msg.clone());
            }
        }
    }

    let record_fail = |msg: String| -> String {
        if let Ok(mut guard) = client_invite_state().lock() {
            guard.recent_failure = Some((invite_key.clone(), Instant::now(), msg.clone()));
        }
        msg
    };

    let candidates =
        crate::state::build_candidate_rendezvous_servers(invite_url, configured_servers);
    let default_hint_port = invite
        .local_hints
        .first()
        .map(|(_, p)| *p)
        .unwrap_or(DEFAULT_GAMESTREAM_HTTP_PORT);

    // 1. Collect & probe LAN / direct endpoints first (invite hints + v1/resolve).
    let mut direct_candidates: Vec<(String, u16)> = Vec::new();
    for (h, p) in &invite.local_hints {
        let entry = (h.clone(), *p);
        if !direct_candidates.contains(&entry) {
            direct_candidates.push(entry);
        }
    }
    let dummy_direct = direct_bin.unwrap_or_else(|| Path::new("/nonexistent"));
    if let Ok(resolved) =
        resolve_p2p_invite_client(dummy_direct, candidates.clone(), &invite.room, &invite.host_id)
    {
        for addr in resolved.addresses {
            let entry = (addr, default_hint_port);
            if !direct_candidates.contains(&entry) {
                direct_candidates.push(entry);
            }
        }
    }
    for (host, port) in &direct_candidates {
        if probe_direct_gamestream_host(host, *port, &invite.host_id) {
            drop_active_tunnel_if_same_or_dead(&invite_key);
            if let Ok(mut guard) = client_invite_state().lock() {
                guard.recent_failure = None;
            }
            return Ok(format_authority_host_port(host, *port));
        }
    }

    // 2. Fall back to P2P hole-punching via v2/identity -> signed v2/open -> piulink-direct.
    let direct_exe = direct_bin
        .filter(|p| p.exists())
        .ok_or_else(|| record_fail("局域网地址不可达，且未找到跨网直连组件 piulink-direct。".into()))?;
    let (client_cert_b64, client_key_path) =
        ensure_client_rsa_identity(stream_bin).map_err(&record_fail)?;

    let identity_winner = race_v2_identity(&candidates, &invite.room).map_err(&record_fail)?;
    if invite.host_key.is_some() && identity_winner.public_direct.as_deref() == Some("disabled") {
        return Err(record_fail(
            "主机的公网入口未开启。请在被控电脑开启「允许公网直连」，或在同一局域网重试。".into(),
        ));
    }

    let tmp_dir =
        std::env::temp_dir().join(format!("pl-mac-p2p-{}", Uuid::new_v4().simple()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&tmp_dir)
            .map_err(|e| record_fail(format!("创建临时校验目录失败：{e}")))?;
    }
    let _tmp_guard = TempDirGuard(tmp_dir.clone());

    let (host_pub_pem, tunnel_host_pin) = validate_host_cert_and_extract_pubkey(
        &tmp_dir,
        &identity_winner.cert_b64,
        invite.host_key.as_deref(),
    )
    .map_err(&record_fail)?;

    let mut ordered_servers = Vec::with_capacity(candidates.len());
    ordered_servers.push(identity_winner.service_base.clone());
    for srv in candidates {
        if srv != identity_winner.service_base {
            ordered_servers.push(srv);
        }
    }

    let mut secret = read_random_secret_32().map_err(&record_fail)?;
    let mut best_open_err: Option<(u8, String)> = None;
    let mut opened: Option<(String, String, String)> = None;

    for server in ordered_servers {
        let mut local_clock = identity_winner.server_clock;
        let mut clock_retried = false;
        let mut rate_limit_retries: u64 = 0;
        loop {
            let offer_id = Uuid::new_v4().simple().to_string();
            let offer_time = anchored_unix_secs(local_clock).map_err(&record_fail)?;
            let wrapped_b64 = rsa_oaep_wrap_secret(&host_pub_pem, &secret).map_err(&record_fail)?;
            let transcript = format!(
                "piulink-punch-v2\n{}\n{offer_id}\n{offer_time}\n{wrapped_b64}",
                invite.room
            );
            let sig_b64 =
                rsa_pkcs1v15_sign_transcript(&client_key_path, &transcript).map_err(&record_fail)?;
            let offer_body = json!({
                "id": offer_id,
                "time": offer_time,
                "wrapped": wrapped_b64,
                "cert": client_cert_b64,
                "signature": sig_b64,
            })
            .to_string();

            let open_url = format!("{server}v2/open");
            match curl_post_rendezvous(&open_url, Some(&invite.room), Some(&offer_body), 8) {
                Ok(resp) if (200..300).contains(&resp.status) => {
                    let val: Value = serde_json::from_str(&resp.body).unwrap_or(Value::Null);
                    let ticket = val
                        .get("ticket")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_owned();
                    if ticket.len() == 64 && ticket.bytes().all(|b| b.is_ascii_hexdigit()) {
                        opened = Some((server.clone(), offer_id, ticket));
                        break;
                    }
                    record_prioritized_error(
                        &mut best_open_err,
                        (1, "邀请服务返回了无效的直连票据。".into()),
                    );
                    break;
                }
                Ok(resp) => {
                    if resp.status == 400 && !clock_retried {
                        if let Some(unix) = resp.server_date {
                            local_clock = Some((unix, Instant::now()));
                            clock_retried = true;
                            continue;
                        }
                    }
                    if resp.status == 429 && rate_limit_retries < 2 {
                        rate_limit_retries += 1;
                        thread::sleep(Duration::from_millis(600 * rate_limit_retries));
                        continue;
                    }
                    record_prioritized_error(
                        &mut best_open_err,
                        map_rendezvous_http_error(resp.status),
                    );
                    break;
                }
                Err(e) => {
                    record_prioritized_error(&mut best_open_err, (0, e));
                    break;
                }
            }
        }
        if opened.is_some() {
            break;
        }
    }

    let (open_base, lease_id, ticket) = match opened {
        Some(v) => v,
        None => {
            secret.fill(0);
            let msg = best_open_err
                .map(|(_, m)| m)
                .unwrap_or_else(|| "所有打洞服务器 v2/open 均未成功。".into());
            return Err(record_fail(msg));
        }
    };

    let transport_key = b64url_nopad(&secret);
    secret.fill(0);

    // Only tear down an existing tunnel before binding if it is for the same invite or dead;
    // preserve a live tunnel to a different host until the new tunnel succeeds.
    drop_active_tunnel_if_same_or_dead(&invite_key);
    let listen_host = pick_non_colliding_loopback_host(&invite.host_id);
    let spawned = match spawn_and_wait_direct_tunnel(
        direct_exe,
        &listen_host,
        &open_base,
        &lease_id,
        &ticket,
        &transport_key,
    ) {
        Ok(s) => s,
        Err(err) => {
            let msg = if invite.host_key.is_some()
                && identity_winner.public_direct.as_deref() == Some("enabled")
            {
                format!(
                    "主机报告公网入口已开启，但本次 P2P 打洞未成功（{err}）。请检查当前网络是否允许 UDP，或切换网络重试。如果愿意给个机会的话，请先升级到最新版本；若问题仍然存在，欢迎加 QQ 群 1132220579 @群主定向微调。"
                )
            } else {
                format!(
                    "本次 P2P 打洞未成功（{err}）。请检查被控电脑是否已开启「允许公网直连」，或切换网络重试。如果愿意给个机会的话，请先升级到最新版本；若问题仍然存在，欢迎加 QQ 群 1132220579 @群主定向微调。"
                )
            };
            return Err(record_fail(msg));
        }
    };

    let target_endpoint =
        format_authority_host_port(&spawned.listen_host, DEFAULT_GAMESTREAM_HTTP_PORT);
    let mut guard = client_invite_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(mut old) = guard.active_tunnel.take() {
        old.shutdown();
    }
    guard.recent_failure = None;
    guard.active_tunnel = Some(ActiveClientTunnel {
        invite_key,
        host_id: invite.host_id,
        host_pin: tunnel_host_pin,
        listen_host: spawned.listen_host,
        companion_port: spawned.companion_port,
        target_endpoint: target_endpoint.clone(),
        child: spawned.child,
        stdin: Some(spawned.stdin),
    });
    Ok(target_endpoint)
}

fn client_identity_cert_paths() -> Option<(PathBuf, PathBuf)> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let dir = home.join("Library/Application Support/PiuLink/client-identity");
    let cert = dir.join("client.crt");
    let key = dir.join("client.key");
    if cert.is_file() && key.is_file() {
        Some((cert, key))
    } else {
        None
    }
}

pub(crate) const PAIRING_GUIDANCE: &str =
    "请先在设备列表中连接这台主机并完成授权，再刷新列表或传输文件。";

fn companion_curl(pin: Option<&str>) -> Result<Command, String> {
    let mut cmd = Command::new("/usr/bin/curl");
    // Keep user curl configuration from overriding the selected peer.
    cmd.args(["-q", "--noproxy", "*"]);
    let pin = pin.ok_or_else(|| PAIRING_GUIDANCE.to_owned())?;
    let pin = pin.trim();
    if pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(PAIRING_GUIDANCE.to_owned());
    }
    // The player stores SHA-256(SPKI) in hex. curl takes that same digest in base64.
    let mut digest = [0_u8; 32];
    for (i, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&pin[i * 2..i * 2 + 2], 16)
            .map_err(|_| PAIRING_GUIDANCE.to_owned())?;
    }
    cmd.arg("--pinnedpubkey")
        .arg(format!("sha256//{}", b64_encode_std(&digest)));
    Ok(cmd)
}

/// Snapshot the endpoint and the selected device identity together. A worker from an
/// old stream must never pick up the next host's credentials after a switch.
#[derive(Clone)]
pub struct CompanionTarget {
    pub host: String,
    pub port: u16,
    pub pin: String,
}

impl CompanionTarget {
    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout: u64,
    ) -> Result<Value, String> {
        companion_json_for_peer(method, &self.host, self.port, path, body, timeout, Some(&self.pin))
    }
}

fn companion_json_for_peer(
    method: &str,
    host: &str,
    companion_port: u16,
    path: &str,
    json_body: Option<&Value>,
    max_time_secs: u64,
    pin: Option<&str>,
) -> Result<Value, String> {
    let authority = format_authority_host_port(host, companion_port);
    let url = format!("https://{authority}{path}");
    let mut cmd = companion_curl(pin)?;
    cmd.args([
        "-sS",
        "-k",
        "-g",
        "--http1.1",
        "--connect-timeout",
        "3",
        "--max-time",
        &max_time_secs.to_string(),
        "-X",
        method,
    ]);
    if let Some((cert, key)) = client_identity_cert_paths() {
        cmd.arg("--cert").arg(cert).arg("--key").arg(key);
    }
    cmd.args(["-w", "\n__STATUS:%{http_code}", &url]);
    let out = if let Some(body) = json_body {
        cmd.args(["-H", "Content-Type: application/json", "--data-binary", "@-"]);
        curl_with_stdin(&mut cmd, body.to_string().as_bytes())
    } else {
        cmd.output()
    }
        .map_err(|e| format!("请求伴随服务 {path} 失败：{e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(if err.is_empty() {
            format!("无法访问远端伴随服务 {path}。")
        } else {
            format!("伴随服务 {path} 请求失败：{err}")
        });
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (body_part, status_part) = text
        .rsplit_once("\n__STATUS:")
        .ok_or_else(|| format!("解析伴随服务 {path} 响应状态失败。"))?;
    let status = status_part
        .trim()
        .parse::<u16>()
        .unwrap_or(0);
    let parsed: Value = serde_json::from_str(body_part.trim()).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        // Peers predating capability discovery still implement individual operations.
        if path == "/v1/capabilities" && matches!(status, 404 | 405 | 501) {
            return Ok(Value::Null);
        }
        let err_msg = parsed
            .get("error")
            .or_else(|| parsed.get("message"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("伴随服务 {path} 返回 HTTP {status}"));
        if err_msg.contains("paired_tls_required") || status == 401 {
            return Err(PAIRING_GUIDANCE.to_owned());
        }
        return Err(err_msg);
    }
    Ok(parsed)
}

pub fn fetch_displays_for_peer(
    host: &str,
    companion_port: u16,
    pin: Option<&str>,
) -> Result<Vec<CompanionDisplayItem>, String> {
    let val = companion_json_for_peer("GET", host, companion_port, "/v1/displays", None, 10, pin)?;
    let arr_opt = val
        .get("displays")
        .or_else(|| val.get("outputs"))
        .and_then(Value::as_array)
        .or_else(|| val.as_array());
    let items = arr_opt
        .map(|arr| {
            arr.iter()
                .filter_map(|v| serde_json::from_value::<CompanionDisplayItem>(v.clone()).ok())
                .filter(|d| !d.id.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Ok(items)
}

fn pick_companion_display_item<'a>(
    items: &'a [CompanionDisplayItem],
    preferred: Option<&str>,
) -> Option<&'a CompanionDisplayItem> {
    let preferred = preferred.map(str::trim).filter(|s| !s.is_empty());
    if let Some(id) = preferred {
        if let Some(found) = items.iter().find(|d| d.id.eq_ignore_ascii_case(id)) {
            return Some(found);
        }
    }
    items
        .iter()
        .find(|d| d.is_selected && !d.is_virtual)
        .or_else(|| items.iter().find(|d| d.is_primary && !d.is_virtual))
        .or_else(|| items.iter().find(|d| !d.is_virtual))
        .or_else(|| items.first())
}

fn pick_companion_display_id(
    items: &[CompanionDisplayItem],
    preferred: Option<&str>,
) -> Option<String> {
    let preferred_trimmed = preferred.map(str::trim).filter(|s| !s.is_empty());
    if let Some(id) = preferred_trimmed {
        if items.is_empty() {
            return Some(id.to_owned());
        }
    }
    pick_companion_display_item(items, preferred).map(|d| d.id.clone())
}

fn build_companion_lease_payload(
    request_id: &str,
    display_id: Option<&str>,
    scale_percent: u32,
    gather_windows: bool,
    access_permit: Option<&str>,
) -> Value {
    // Non-exclusive display selection must not carry width/height/fps: Windows Host
    // rejects that combination with 400 invalid_resolution, which leaves the launch
    // gate unarmed.
    let mut payload = json!({
        "requestId": request_id,
        "exclusive": false,
    });
    if let Some(disp) = display_id.map(str::trim).filter(|s| !s.is_empty()) {
        payload["deviceId"] = json!(disp);
        if gather_windows {
            payload["gatherWindows"] = json!(true);
        }
        if scale_percent > 0 {
            payload["scalePercent"] = json!(scale_percent);
        }
    }
    if let Some(permit) = access_permit.map(str::trim).filter(|s| !s.is_empty()) {
        payload["accessPermit"] = json!(permit);
    }
    payload
}

#[allow(clippy::too_many_arguments)]
pub fn request_companion_lease_with_resolution(
    peer: &CompanionTarget,
    display_id: Option<&str>,
    _width: u32,
    _height: u32,
    _fps: u32,
    scale_percent: u32,
    gather_windows: bool,
    access_permit: Option<&str>,
) -> (Option<String>, Option<(u32, u32)>) {
    let request_id = Uuid::new_v4().to_string();
    let displays = fetch_displays_for_peer(&peer.host, peer.port, Some(&peer.pin)).unwrap_or_default();
    let picked_item = pick_companion_display_item(&displays, display_id);
    let host_display_size = picked_item
        .filter(|d| d.width >= 320 && d.height >= 240)
        .map(|d| (d.width, d.height));
    let resolved = pick_companion_display_id(&displays, display_id);
    let payload = build_companion_lease_payload(
        &request_id,
        resolved.as_deref(),
        scale_percent,
        gather_windows,
        access_permit,
    );
    let val = match peer.request(
        "POST",
        "/v1/displays/select",
        Some(&payload),
        25,
    ) {
        Ok(val) => val,
        Err(err) => {
            eprintln!("PiuLinkStream: companion display lease failed: {err}");
            return (None, host_display_size);
        }
    };
    let session_id = val
        .get("lease")
        .or_else(|| val.get("sessionId"))
        .or_else(|| val.get("requestId"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or(request_id);
    (Some(session_id), host_display_size)
}

#[allow(clippy::too_many_arguments)]
pub fn request_companion_lease(
    peer: &CompanionTarget,
    display_id: Option<&str>,
    width: u32,
    height: u32,
    fps: u32,
    scale_percent: u32,
    gather_windows: bool,
    access_permit: Option<&str>,
) -> Option<String> {
    request_companion_lease_with_resolution(
        peer,
        display_id,
        width,
        height,
        fps,
        scale_percent,
        gather_windows,
        access_permit,
    )
    .0
}

pub fn companion_diagnostics_upload(
    peer: &CompanionTarget,
    receipt: &str,
) -> Result<Value, String> {
    peer.request(
        "POST",
        "/v1/diagnostics/upload",
        Some(&json!({
            "correlationId": receipt,
            "clientPlatform": "macos-client",
            "clientReportId": receipt,
        })),
        6,
    )
}

pub fn call_companion_session_display(
    peer: &CompanionTarget,
    session_id: &str,
    mut action_payload: Value,
) -> Result<Value, String> {
    if session_id.trim().is_empty() {
        return Err("当前串流会话尚未获得 sessionId，无法控制远端显示器。".into());
    }
    if let Some(obj) = action_payload.as_object_mut() {
        obj.insert("sessionId".into(), json!(session_id.trim()));
    } else {
        return Err("无效的显示器会话指令载荷。".into());
    }
    peer.request(
        "POST",
        "/v1/displays/session",
        Some(&action_payload),
        25,
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDisplayTabItem {
    pub index: u32,
    pub id: String,
    pub title: String,
    pub is_primary: bool,
    pub current: bool,
}

fn is_generic_companion_display_name(s: &str, one_based: usize) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with(r"\\.\display")
        || (lower.starts_with("display")
            && lower[7..].trim().chars().all(|c| c.is_ascii_digit()))
    {
        return true;
    }
    matches!(
        lower.as_str(),
        "display"
            | "monitor"
            | "screen"
            | "default"
            | "generic pnp monitor"
            | "通用即插即用监视器"
            | "显示器"
            | "屏幕"
    ) || lower == format!("screen {one_based}")
        || lower == format!("monitor {one_based}")
        || lower == format!("display {one_based}")
        || trimmed == format!("屏幕 {one_based}")
        || trimmed == format!("显示器 {one_based}")
}

pub fn format_companion_display_tab_title(
    index: usize,
    raw_name: &str,
    width: u32,
    height: u32,
    is_virtual: bool,
) -> String {
    let num = index + 1;
    let cleaned = raw_name
        .trim()
        .trim_start_matches(r"\\.\")
        .split(" · ")
        .next()
        .unwrap_or("")
        .trim();
    if is_virtual {
        return format!("屏幕 {num} · 虚拟");
    }
    if !is_generic_companion_display_name(cleaned, num) {
        let mut short: String = cleaned.chars().take(18).collect();
        if cleaned.chars().count() > 18 {
            short.push('…');
        }
        let prefix_num = format!("{num} · ");
        if short.starts_with(&prefix_num) {
            return short;
        }
        return format!("{num} · {short}");
    }
    if width > 0 && height > 0 {
        format!("屏幕 {num} · {width}×{height}")
    } else {
        format!("屏幕 {num}")
    }
}

pub fn build_companion_display_tabs_from_json(
    inventory: &Value,
    session_resp: Option<&Value>,
    override_active_id: Option<&str>,
    fallback_preferred_id: Option<&str>,
) -> Vec<CompanionDisplayTabItem> {
    struct RawTabEntry {
        orig_pos: usize,
        capture_index: Option<u32>,
        device_id: String,
        session_key: String,
        name: String,
        width: u32,
        height: u32,
        is_primary: bool,
        is_virtual: bool,
        is_selected: bool,
    }

    let inv_root = inventory.get("inventory").unwrap_or(inventory);
    let inv_items = inv_root
        .get("displays")
        .or_else(|| inv_root.get("outputs"))
        .and_then(Value::as_array)
        .or_else(|| inv_root.as_array())
        .cloned()
        .unwrap_or_default();

    let bool_any = |item: &Value, keys: &[&str], default_val: bool| -> bool {
        for k in keys {
            if let Some(b) = item.get(*k).and_then(Value::as_bool) {
                return b;
            }
        }
        default_val
    };
    let str_any = |item: &Value, keys: &[&str]| -> String {
        for k in keys {
            if let Some(v) = item.get(*k) {
                if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    return s.to_owned();
                }
                if let Some(n) = v.as_u64() {
                    return n.to_string();
                }
            }
        }
        String::new()
    };

    let mut entries: Vec<RawTabEntry> = Vec::new();
    for (pos, item) in inv_items.iter().enumerate() {
        let active = bool_any(item, &["active"], true) && bool_any(item, &["captureAllowed"], true);
        if !active {
            continue;
        }
        let device_id = str_any(item, &["deviceId", "id", "key"]);
        let session_key = str_any(item, &["sessionOutputKey", "key"]);
        if device_id.is_empty() && session_key.is_empty() {
            continue;
        }
        let capture_index = item
            .get("captureIndex")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok());
        let name = str_any(item, &["name", "friendlyName", "windowsName"]);
        let width = item.get("width").and_then(Value::as_u64).unwrap_or(0) as u32;
        let height = item.get("height").and_then(Value::as_u64).unwrap_or(0) as u32;
        entries.push(RawTabEntry {
            orig_pos: pos,
            capture_index,
            device_id,
            session_key,
            name,
            width,
            height,
            is_primary: bool_any(item, &["isPrimary", "primary", "main"], false),
            is_virtual: bool_any(item, &["isVirtual", "virtual"], false),
            is_selected: bool_any(item, &["isSelected", "selected", "capture"], false),
        });
    }

    if let Some(sess_outputs) = session_resp
        .and_then(|v| v.get("outputs"))
        .and_then(Value::as_array)
    {
        let any_sess_captured = sess_outputs
            .iter()
            .any(|o| bool_any(o, &["capture"], false) && bool_any(o, &["active"], true));
        if any_sess_captured {
            for e in &mut entries {
                e.is_selected = false;
            }
        }
        for (pos, out) in sess_outputs.iter().enumerate() {
            let active =
                bool_any(out, &["active"], true) && bool_any(out, &["captureAllowed"], true);
            if !active {
                continue;
            }
            let out_key = str_any(out, &["key", "id", "deviceId"]);
            if out_key.is_empty() {
                continue;
            }
            let out_capture = bool_any(out, &["capture"], false);
            if let Some(existing) = entries.iter_mut().find(|e| {
                (!e.session_key.is_empty() && e.session_key.eq_ignore_ascii_case(&out_key))
                    || (!e.device_id.is_empty() && e.device_id.eq_ignore_ascii_case(&out_key))
            }) {
                if existing.session_key.is_empty() {
                    existing.session_key = out_key;
                }
                if out_capture {
                    existing.is_selected = true;
                }
                if existing.name.is_empty() {
                    existing.name = str_any(out, &["name"]);
                }
            } else {
                let next_pos = entries.len() + pos;
                entries.push(RawTabEntry {
                    orig_pos: next_pos,
                    capture_index: None,
                    device_id: out_key.clone(),
                    session_key: out_key,
                    name: str_any(out, &["name"]),
                    width: 0,
                    height: 0,
                    is_primary: bool_any(out, &["isPrimary", "primary", "main"], false),
                    is_virtual: bool_any(out, &["isVirtual", "virtual"], false),
                    is_selected: out_capture,
                });
            }
        }
    }

    entries.sort_by_key(|e| (e.capture_index.unwrap_or(u32::MAX), e.orig_pos));
    if entries.is_empty() {
        return Vec::new();
    }

    let matches_id = |e: &RawTabEntry, target: &str| -> bool {
        let t = target.trim();
        !t.is_empty()
            && ((!e.device_id.is_empty() && e.device_id.eq_ignore_ascii_case(t))
                || (!e.session_key.is_empty() && e.session_key.eq_ignore_ascii_case(t)))
    };

    let active_idx = override_active_id
        .and_then(|id| entries.iter().position(|e| matches_id(e, id)))
        .or_else(|| entries.iter().position(|e| e.is_selected))
        .or_else(|| {
            fallback_preferred_id.and_then(|id| entries.iter().position(|e| matches_id(e, id)))
        })
        .or_else(|| entries.iter().position(|e| e.is_primary && !e.is_virtual))
        .or_else(|| entries.iter().position(|e| !e.is_virtual))
        .unwrap_or(0);

    entries
        .into_iter()
        .enumerate()
        .map(|(idx, e)| {
            let id = if !e.device_id.is_empty() {
                e.device_id
            } else {
                e.session_key
            };
            let title = format_companion_display_tab_title(
                idx,
                &e.name,
                e.width,
                e.height,
                e.is_virtual,
            );
            CompanionDisplayTabItem {
                index: idx as u32,
                id,
                title,
                is_primary: e.is_primary,
                current: idx == active_idx,
            }
        })
        .collect()
}

pub fn query_companion_display_tabs(
    peer: &CompanionTarget,
    session_id: Option<&str>,
    preferred_display_id: Option<&str>,
) -> Result<Vec<CompanionDisplayTabItem>, String> {
    let inv = peer.request("GET", "/v1/displays", None, 10)?;
    let sess = session_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|sid| {
            call_companion_session_display(
                peer,
                sid,
                json!({ "action": "list" }),
            )
            .ok()
        });
    Ok(build_companion_display_tabs_from_json(
        &inv,
        sess.as_ref(),
        None,
        preferred_display_id,
    ))
}

pub fn sync_companion_display_tabs_with_session(
    peer: &CompanionTarget,
    session_resp: &Value,
) -> Vec<CompanionDisplayTabItem> {
    let inv = peer.request("GET", "/v1/displays", None, 4)
        .unwrap_or(Value::Null);
    build_companion_display_tabs_from_json(&inv, Some(session_resp), None, None)
}

pub fn switch_companion_display_and_build_tabs(
    peer: &CompanionTarget,
    session_id: Option<&str>,
    display_index: u32,
    display_id: &str,
) -> Result<Vec<CompanionDisplayTabItem>, String> {
    let mut target_id = display_id.trim().to_owned();
    if target_id.is_empty() {
        let current_tabs = query_companion_display_tabs(peer, session_id, None)?;
        if let Some(found) = current_tabs.get(display_index as usize) {
            target_id = found.id.clone();
        }
    }
    if target_id.is_empty() {
        return Err("未找到目标显示器标识。".into());
    }

    let mut session_capture_resp: Option<Value> = None;
    let mut switched = false;
    if let Some(sid) = session_id.map(str::trim).filter(|s| !s.is_empty()) {
        match call_companion_session_display(
            peer,
            sid,
            json!({
                "action": "capture",
                "key": target_id,
            }),
        ) {
            Ok(resp) => {
                switched = true;
                session_capture_resp = Some(resp);
            }
            Err(err) => {
                let is_unsupported = err.contains("unsupported_session_action")
                    || err.contains("HTTP 404")
                    || err.contains("not_found");
                if !is_unsupported {
                    return Err(err);
                }
            }
        }
    }

    if !switched {
        let req_id = session_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let payload = build_companion_lease_payload(&req_id, Some(&target_id), 0, false, None);
        peer.request(
            "POST",
            "/v1/displays/select",
            Some(&payload),
            5,
        )?;
    }

    let inv = peer.request("GET", "/v1/displays", None, 4)
        .unwrap_or(Value::Null);
    Ok(build_companion_display_tabs_from_json(
        &inv,
        session_capture_resp.as_ref(),
        Some(&target_id),
        None,
    ))
}

fn peer_features(host: &str, port: u16, pin: &str) -> Result<Value, String> {
    companion_json_for_peer("GET", host, port, "/v1/capabilities", None, 3, Some(pin))
}

fn check_upload_features(features: &Value) -> Result<(), String> {
    if features["transferUpload"] != false {
        return Ok(());
    }
    if features["fileReceiverPort"].as_u64().is_some_and(|p| (1..=65535).contains(&p)) {
        return Err("这台主机仅支持通过专用文件接收器收件。请使用支持该接收器的客户端，当前页面可浏览和下载。".into());
    }
    Err("这台主机不支持从此页面上传文件或文件夹，仍可浏览和下载已授权的文件。".into())
}

pub(crate) fn check_peer_upload(host: &str, port: u16, pin: &str) -> Result<(), String> {
    check_upload_features(&peer_features(host, port, pin)?)
}

pub(crate) fn check_system_ssh(host: &str, port: u16, pin: &str) -> Result<(), String> {
    let features = peer_features(host, port, pin)?;
    if features["terminal"] != false {
        return Ok(());
    }
    if features["sshProfile"] != true {
        return Err("这台主机未提供内置终端或 SSH 配置。请向主机管理员确认可用的远程登录方式。".into());
    }
    // The OS handles ssh://. Only check availability. Never construct a URL from peer data.
    match companion_json_for_peer("GET", host, port, "/v1/ssh", None, 3, Some(pin)) {
        Ok(profile) if profile["enabled"] == false => Err(
            "主机的系统 SSH 暂不可用。请向主机管理员核对远程登录配置。".into()
        ),
        Ok(profile) if profile["port"].as_u64() == Some(22) => Ok(()),
        Ok(_) => Err("系统 SSH 配置未返回可用的默认端口。请向主机管理员核对远程登录配置。".into()),
        Err(e) if e == "remote_login_unavailable" => Err(
            "此主机没有内置终端，系统 SSH 暂不可用。请在主机的「系统设置 → 通用 → 共享」中核对「远程登录」状态。".into()
        ),
        Err(e) if e == "permanent_trust_required" => Err(
            "此主机只向长期信任的设备提供 SSH 配置。请向主机管理员确认设备授权。".into()
        ),
        Err(e) => Err(e),
    }
}

pub fn companion_transfer_roots(host: &str, companion_port: u16, pin: &str) -> Result<Value, String> {
    companion_json_for_peer("GET", host, companion_port, "/v1/transfer/roots", None, 6, Some(pin))
}

pub fn companion_transfer_list(
    host: &str,
    companion_port: u16,
    path: &str,
    pin: &str,
) -> Result<Value, String> {
    companion_json_for_peer(
        "POST",
        host,
        companion_port,
        "/v1/transfer/list",
        Some(&json!({ "path": path })),
        8,
        Some(pin),
    )
}

pub fn companion_transfer_download(
    host: &str,
    companion_port: u16,
    remote_path: &str,
    local_dest_path: &Path,
    pin: &str,
) -> Result<PathBuf, String> {
    if let Some(parent) = local_dest_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建下载目录 {} 失败：{e}", parent.display()))?;
    }
    let authority = format_authority_host_port(host, companion_port);
    let url = format!("https://{authority}/v1/transfer/download");
    let body = json!({ "path": remote_path }).to_string();
    let mut cmd = companion_curl(Some(pin))?;
    cmd.args([
        "-sS",
        "-k",
        "-g",
        "--http1.1",
        "--connect-timeout",
        "4",
        "--max-time",
        "300",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "--data-binary",
        "@-",
        "-o",
    ]);
    let partial = local_dest_path.with_file_name(format!(".piulink-{}.part", Uuid::new_v4()));
    cmd.arg(&partial);
    if let Some((cert, key)) = client_identity_cert_paths() {
        cmd.arg("--cert").arg(cert).arg("--key").arg(key);
    }
    cmd.args(["-w", "%{http_code}", &url]);
    let out = curl_with_stdin(&mut cmd, body.as_bytes())
        .map_err(|e| {
            let _ = fs::remove_file(&partial);
            format!("下载远端文件失败：{e}")
        })?;
    let status = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u16>()
        .unwrap_or(0);
    if !out.status.success() || !(200..300).contains(&status) {
        let _ = fs::remove_file(&partial);
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(if !stderr.is_empty() {
            format!("下载远端文件失败：{stderr}")
        } else {
            format!("下载远端文件失败（HTTP {status}）。")
        });
    }
    fs::rename(&partial, local_dest_path).map_err(|e| {
        let _ = fs::remove_file(&partial);
        format!("保存远端文件失败：{e}")
    })?;
    Ok(local_dest_path.to_path_buf())
}

fn upload_config(path: &Path, remote_dir: &str) -> Result<String, String> {
    let local = path.to_str().ok_or_else(|| "无效的本地路径。".to_owned())?;
    let file_name = path.file_name().and_then(|n| n.to_str())
        .ok_or_else(|| "无效的本地文件名。".to_owned())?;
    if file_name.contains('\\') || local.chars().chain(remote_dir.chars()).any(char::is_control) {
        return Err("上传路径含非法字符。".to_owned());
    }
    let mut encoded = String::new();
    for b in file_name.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    let target_path = if remote_dir.trim().is_empty() {
        file_name.to_owned()
    } else {
        let sep = if remote_dir.contains('\\') { '\\' } else { '/' };
        format!("{}{sep}{file_name}", remote_dir.trim_end_matches(['/', '\\']))
    };
    let local = escape_curl_config_value(local).ok_or_else(|| "本地路径无效。".to_owned())?;
    let target = escape_curl_config_value(&target_path).ok_or_else(|| "远程目录无效。".to_owned())?;
    // The inbox accepts a percent-encoded basename. Keep the path for older peers.
    Ok(format!(
        "header = \"X-PiuLink-Filename: {encoded}\"\nheader = \"X-PiuLink-Path: {target}\"\ndata-binary = \"@{local}\"\n"
    ))
}

pub fn companion_transfer_upload(
    host: &str,
    companion_port: u16,
    local_path: &Path,
    remote_dir: &str,
    pin: &str,
) -> Result<Value, String> {
    if !local_path.is_file() {
        return Err(format!("本地文件不存在：{}", local_path.display()));
    }
    let config = upload_config(local_path, remote_dir)?;
    let authority = format_authority_host_port(host, companion_port);
    let url = format!("https://{authority}/v1/transfer/upload");
    let mut cmd = companion_curl(Some(pin))?;
    cmd.args([
        "-sS",
        "-k",
        "-g",
        "--http1.1",
        "--connect-timeout",
        "4",
        "--max-time",
        "300",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/octet-stream",
        "--config",
        "-",
    ]);
    if let Some((cert, key)) = client_identity_cert_paths() {
        cmd.arg("--cert").arg(cert).arg("--key").arg(key);
    }
    cmd.args(["-w", "\n__STATUS:%{http_code}", &url]);
    let out = curl_with_stdin(&mut cmd, config.as_bytes())
        .map_err(|e| format!("上传文件到主机失败：{e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(format!("上传文件到主机失败：{err}"));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (body_part, status_part) = text
        .rsplit_once("\n__STATUS:")
        .ok_or_else(|| "解析文件上传响应失败。".to_owned())?;
    let status = status_part.trim().parse::<u16>().unwrap_or(0);
    let parsed: Value = serde_json::from_str(body_part.trim()).unwrap_or(Value::Null);
    if !(200..300).contains(&status) {
        let err_msg = parsed
            .get("error")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("上传文件失败（HTTP {status}）。"));
        return Err(match err_msg.as_str() {
            "permanent_trust_required" => "此主机只允许长期信任的设备向收件箱上传文件。".to_owned(),
            "transfer_unavailable" => "此主机的文件接收服务尚未就绪。".to_owned(),
            "authorization_revoked" => "主机已撤销本次传输授权。".to_owned(),
            _ => err_msg,
        });
    }
    Ok(parsed)
}

const SENSITIVE_PASTEBOARD_TYPES: [&str; 4] = [
    "org.nspasteboard.ConcealedType",
    "org.nspasteboard.TransientType",
    "org.nspasteboard.AutoGeneratedType",
    "com.agilebits.onepassword",
];

#[derive(Clone, Debug, PartialEq, Eq)]
struct ClipboardSyncSnapshot {
    sequence: u64,
    text: Option<String>,
    applied: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ClipboardWriteOutcome {
    Applied,
    ApplyRemote(String),
    RetryWithSequence(u64),
    Ignored,
}

fn has_sensitive_pasteboard_type<'a>(types: impl IntoIterator<Item = &'a str>) -> bool {
    types.into_iter().any(|ty| {
        let trimmed = ty.trim();
        SENSITIVE_PASTEBOARD_TYPES
            .iter()
            .any(|sensitive| trimmed.eq_ignore_ascii_case(sensitive))
    })
}

fn local_pasteboard_is_sensitive() -> bool {
    let out = Command::new("/usr/bin/osascript")
        .args([
            "-l",
            "JavaScript",
            "-e",
            "ObjC.import('AppKit'); var ts = $.NSPasteboard.generalPasteboard.types; var out = []; if (ts) { for (var i = 0; i < ts.count; i++) out.push(ObjC.unwrap(ts.objectAtIndex(i))); } out.join('\\n');",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(out) = out else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    has_sensitive_pasteboard_type(stdout.lines())
}

fn resolve_clipboard_session_id(session_id: Option<&str>) -> String {
    if let Some(raw) = session_id.map(str::trim) {
        if raw.len() == 36 && Uuid::parse_str(raw).is_ok() {
            return raw.to_owned();
        }
    }
    Uuid::new_v4().hyphenated().to_string()
}

fn build_clipboard_poll_payload(session_id: &str, last_remote_seq: Option<u64>) -> Value {
    match last_remote_seq {
        Some(seq) => json!({ "sessionId": session_id, "sequence": seq }),
        None => json!({ "sessionId": session_id }),
    }
}

fn build_clipboard_write_payload(session_id: &str, remote_seq: u64, text: &str) -> Value {
    json!({
        "sessionId": session_id,
        "sequence": remote_seq,
        "text": text,
    })
}

fn parse_clipboard_snapshot(val: &Value) -> Option<ClipboardSyncSnapshot> {
    let sequence = val.get("sequence").and_then(Value::as_u64)?;
    let text = val
        .get("text")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let applied = val
        .get("applied")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(ClipboardSyncSnapshot {
        sequence,
        text,
        applied,
    })
}

fn classify_clipboard_write_response(
    sent_seq: u64,
    snap: &ClipboardSyncSnapshot,
    last_local: Option<&str>,
) -> ClipboardWriteOutcome {
    if snap.applied {
        return ClipboardWriteOutcome::Applied;
    }
    if let Some(ref remote_text) = snap.text {
        if !remote_text.is_empty() && last_local != Some(remote_text.as_str()) {
            return ClipboardWriteOutcome::ApplyRemote(remote_text.clone());
        }
    }
    if snap.sequence != sent_seq {
        return ClipboardWriteOutcome::RetryWithSequence(snap.sequence);
    }
    ClipboardWriteOutcome::Ignored
}

pub fn sync_companion_clipboard(
    peer: &CompanionTarget,
    session_id: Option<&str>,
    privacy_filter: bool,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    use std::io::Write;
    use std::process::Stdio;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let session_id = resolve_clipboard_session_id(session_id);

    let poll_clipboard = |last_remote_seq: Option<u64>| -> Option<ClipboardSyncSnapshot> {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let payload = build_clipboard_poll_payload(&session_id, last_remote_seq);
        if let Ok(val) = peer.request(
            "POST",
            "/v1/displays/clipboard",
            Some(&payload),
            3,
        ) {
            if let Some(snap) = parse_clipboard_snapshot(&val) {
                return Some(snap);
            }
        }
        let val = peer.request(
            "GET",
            "/v1/displays/clipboard",
            None,
            3,
        )
        .ok()?;
        parse_clipboard_snapshot(&val)
    };

    let write_clipboard = |remote_seq: u64, local_text: &str| -> Option<ClipboardSyncSnapshot> {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let payload = build_clipboard_write_payload(&session_id, remote_seq, local_text);
        let val = peer.request(
            "POST",
            "/v1/displays/clipboard",
            Some(&payload),
            3,
        )
        .ok()?;
        parse_clipboard_snapshot(&val)
    };

    let read_local_raw = || -> Option<String> {
        if cancel.load(Ordering::Acquire) {
            return None;
        }
        let out = Command::new("/usr/bin/pbpaste")
            .env("LC_ALL", "en_US.UTF-8")
            .output().ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8(out.stdout).ok()?;
        if text.len() > 256 * 1024 || text.contains('\0') {
            return None;
        }
        Some(text)
    };

    let write_local = |text: &str| {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        if let Ok(mut child) = Command::new("/usr/bin/pbcopy")
            .env("LC_ALL", "en_US.UTF-8")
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

    let mut last_local = read_local_raw();
    let mut last_remote_seq = poll_clipboard(None).map(|snap| snap.sequence);

    while !cancel.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(450));
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let current_local = read_local_raw();
        if let Some(ref local_text) = current_local {
            if !local_text.is_empty() && last_local.as_ref() != Some(local_text) {
                if privacy_filter && local_pasteboard_is_sensitive() {
                    last_local = Some(local_text.clone());
                    if let Some(snap) = poll_clipboard(last_remote_seq) {
                        last_remote_seq = Some(snap.sequence);
                    }
                    continue;
                }
                let target_seq = last_remote_seq
                    .or_else(|| poll_clipboard(None).map(|snap| snap.sequence));
                if let Some(remote_seq) = target_seq {
                    if let Some(snap) = write_clipboard(remote_seq, local_text) {
                        last_remote_seq = Some(snap.sequence);
                        match classify_clipboard_write_response(
                            remote_seq,
                            &snap,
                            last_local.as_deref(),
                        ) {
                            ClipboardWriteOutcome::Applied => {
                                last_local = Some(local_text.clone());
                                continue;
                            }
                            ClipboardWriteOutcome::ApplyRemote(remote_text) => {
                                write_local(&remote_text);
                                last_local = Some(remote_text);
                                continue;
                            }
                            ClipboardWriteOutcome::RetryWithSequence(fresh_seq) => {
                                if let Some(retry_snap) = write_clipboard(fresh_seq, local_text) {
                                    last_remote_seq = Some(retry_snap.sequence);
                                    if retry_snap.applied {
                                        last_local = Some(local_text.clone());
                                    }
                                }
                                continue;
                            }
                            ClipboardWriteOutcome::Ignored => {}
                        }
                    }
                }
            }
        }
        if let Some(snap) = poll_clipboard(last_remote_seq) {
            let changed = last_remote_seq.map_or(true, |prev| snap.sequence != prev);
            if changed {
                if let Some(remote_text) = snap.text {
                    if !remote_text.is_empty() && last_local.as_ref() != Some(&remote_text) {
                        write_local(&remote_text);
                        last_local = Some(remote_text);
                    }
                }
            }
            last_remote_seq = Some(snap.sequence);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_features_respect_legacy_peers_and_receiver_only_hosts() {
        for value in [Value::Null, json!({}), json!({"transferUpload": true})] {
            assert!(check_upload_features(&value).is_ok());
        }
        for port in [0, 65536] {
            let err = check_upload_features(&json!({"transferUpload": false, "fileReceiverPort": port})).unwrap_err();
            assert!(!err.contains("专用文件接收器"));
        }
        let err = check_upload_features(&json!({"transferUpload": false, "fileReceiverPort": 48012})).unwrap_err();
        assert!(err.contains("专用文件接收器"));
    }

    #[test]
    fn companion_pin_requires_a_full_spki_hash() {
        assert_eq!(companion_curl(None).unwrap_err(), PAIRING_GUIDANCE);
        for invalid in ["", "zz", &"F".repeat(63), &"z".repeat(64)] {
            assert_eq!(companion_curl(Some(invalid)).unwrap_err(), PAIRING_GUIDANCE);
        }
        let cmd = companion_curl(Some(&"AB".repeat(32))).unwrap();
        let args = cmd.get_args().collect::<Vec<_>>();
        assert_eq!(args[0], "-q");
        assert_eq!(args[3], "--pinnedpubkey");
        assert_eq!(args[4], "sha256//q6urq6urq6urq6urq6urq6urq6urq6urq6urq6urq6s=");
    }

    #[test]
    fn upload_uses_a_utf8_basename_and_rejects_header_injection() {
        let cfg = upload_config(Path::new("/tmp/中 a+%#.txt"), r"C:\Inbox").unwrap();
        assert!(cfg.contains("X-PiuLink-Filename: %E4%B8%AD%20a%2B%25%23.txt\""));
        assert!(cfg.contains(r"X-PiuLink-Path: C:\\Inbox\\中 a+%#.txt"));
        assert!(upload_config(Path::new("bad\nname"), "").is_err());
        assert!(upload_config(Path::new("file"), "path\r\nFake: yes").is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn curl_upload_preserves_bytes_and_encodes_basename_on_the_wire() {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                if let Ok((stream, _)) = listener.accept() { break stream; }
                assert!(std::time::Instant::now() < deadline, "curl did not reach local fixture");
                std::thread::sleep(Duration::from_millis(10));
            };
            stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut request = Vec::new();
            let mut chunk = [0u8; 4096];
            while !request.ends_with(b"payload\0\r\n") {
                let n = stream.read(&mut chunk).unwrap();
                if n == 0 { break; }
                request.extend_from_slice(&chunk[..n]);
            }
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}").unwrap();
            request
        });
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("中 a+%#.txt");
        std::fs::write(&path, b"payload\0\r\n").unwrap();
        let config = upload_config(&path, "").unwrap();
        let mut cmd = Command::new("/usr/bin/curl");
        cmd.args(["-q", "--noproxy", "*", "--config", "-", "--max-time", "4"]);
        cmd.arg(format!("http://{addr}/v1/transfer/upload"));
        assert!(!format!("{cmd:?}").contains("中"));
        let out = curl_with_stdin(&mut cmd, config.as_bytes()).unwrap();
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
        assert!(out.status.success());
        let request = server.join().unwrap();
        assert!(request.ends_with(b"payload\0\r\n"));
        assert!(String::from_utf8_lossy(&request).contains("X-PiuLink-Filename: %E4%B8%AD%20a%2B%25%23.txt\r\n"));
    }

    #[test]
    fn clipboard_session_id_uses_valid_uuid_or_generates_one() {
        let valid = "2ada6f80-d8de-4aa3-9dda-6d586923f155";
        assert_eq!(resolve_clipboard_session_id(Some(valid)), valid);
        assert_eq!(resolve_clipboard_session_id(Some(&format!(" {valid} "))), valid);

        for invalid in [None, Some(""), Some("not-a-uuid"), Some("2ada6f80d8de4aa39dda6d586923f155")] {
            let generated = resolve_clipboard_session_id(invalid);
            assert_eq!(generated.len(), 36);
            assert!(Uuid::parse_str(&generated).is_ok());
        }
    }

    #[test]
    fn clipboard_payloads_include_session_id_and_cas_sequence() {
        let sid = "2ada6f80-d8de-4aa3-9dda-6d586923f155";
        let initial_poll = build_clipboard_poll_payload(sid, None);
        assert_eq!(initial_poll, json!({ "sessionId": sid }));

        let seq_poll = build_clipboard_poll_payload(sid, Some(12));
        assert_eq!(seq_poll, json!({ "sessionId": sid, "sequence": 12 }));

        let write = build_clipboard_write_payload(sid, 12, "hello world");
        assert_eq!(
            write,
            json!({
                "sessionId": sid,
                "sequence": 12,
                "text": "hello world",
            })
        );
    }

    #[test]
    fn clipboard_snapshot_and_cas_outcome_classification() {
        let applied_snap = parse_clipboard_snapshot(&json!({
            "sequence": 13,
            "text": null,
            "applied": true,
        }))
        .unwrap();
        assert_eq!(
            classify_clipboard_write_response(12, &applied_snap, Some("old")),
            ClipboardWriteOutcome::Applied
        );

        let conflict_with_text = parse_clipboard_snapshot(&json!({
            "sequence": 15,
            "text": "remote newer",
            "applied": false,
        }))
        .unwrap();
        assert_eq!(
            classify_clipboard_write_response(12, &conflict_with_text, Some("old")),
            ClipboardWriteOutcome::ApplyRemote("remote newer".into())
        );

        let conflict_retry = parse_clipboard_snapshot(&json!({
            "sequence": 16,
            "text": null,
            "applied": false,
        }))
        .unwrap();
        assert_eq!(
            classify_clipboard_write_response(12, &conflict_retry, Some("old")),
            ClipboardWriteOutcome::RetryWithSequence(16)
        );

        let ignored = parse_clipboard_snapshot(&json!({
            "sequence": 12,
            "text": "",
            "applied": false,
        }))
        .unwrap();
        assert_eq!(
            classify_clipboard_write_response(12, &ignored, Some("old")),
            ClipboardWriteOutcome::Ignored
        );
    }

    #[test]
    fn sensitive_pasteboard_type_detection_blocks_password_managers() {
        assert!(has_sensitive_pasteboard_type([
            "public.utf8-plain-text",
            "org.nspasteboard.ConcealedType",
        ]));
        assert!(has_sensitive_pasteboard_type(["org.nspasteboard.TransientType"]));
        assert!(has_sensitive_pasteboard_type(["org.nspasteboard.AutoGeneratedType"]));
        assert!(has_sensitive_pasteboard_type(["com.agilebits.onepassword"]));
        assert!(!has_sensitive_pasteboard_type([
            "public.utf8-plain-text",
            "public.html",
        ]));
    }

    #[test]
    fn parse_client_invite_url_supports_2_part_and_5_part_fragments() {
        let room = "a".repeat(64);
        let key = "B".repeat(64);
        let sec = "c".repeat(64);
        let id = "2ada6f80-d8de-4aa3-9dda-6d586923f155";

        let two_part = format!("https://47.93.41.226:8443/piulink/join#{room}.{id}");
        let parsed2 = parse_client_invite_url(&two_part).unwrap();
        assert_eq!(parsed2.service_base, "https://47.93.41.226:8443/piulink/");
        assert_eq!(parsed2.room, room);
        assert_eq!(parsed2.host_id, id);
        assert_eq!(parsed2.host_key, None);
        assert!(parsed2.local_hints.is_empty());

        let five_part = format!(
            "https://atipiu.org:8443/piulink/join#{room}.{id}.{key}.{sec}.192.168.1.4~100.64.2.9:49010~[fd00::7]:49010"
        );
        let parsed5 = parse_client_invite_url(&five_part).unwrap();
        assert_eq!(parsed5.host_key.as_deref(), Some(key.as_str()));
        assert_eq!(
            parsed5.access_secret.as_deref(),
            Some(sec.to_ascii_uppercase().as_str())
        );
        assert_eq!(
            parsed5.local_hints,
            vec![
                ("192.168.1.4".into(), 48989),
                ("100.64.2.9".into(), 49010),
                ("fd00::7".into(), 49010),
            ]
        );

        assert!(parse_client_invite_url(&two_part.replace("https://", "http://")).is_err());
        assert!(parse_client_invite_url(&five_part.replace("192.168.1.4", "8.8.8.8")).is_err());
        assert!(parse_client_invite_url(&five_part.replace(":49010", ":80")).is_err());
    }

    #[test]
    fn split_curl_http_response_handles_proxy_headers_and_400_date() {
        let proxied = "HTTP/1.1 200 Connection established\r\n\r\nHTTP/1.1 200 OK\r\nDate: Friday, 18-Dec-26 16:37:42 GMT\r\nContent-Type: application/json\r\n\r\n{\"ticket\":\"abc\"}";
        let (body, date) = split_curl_http_response(proxied);
        assert_eq!(body, "{\"ticket\":\"abc\"}");
        assert_eq!(date, Some(1_797_611_862));

        let err_400 = "HTTP/1.1 400 Bad Request\r\ndate: Fri Dec 18 16:37:42 2026\r\nContent-Length: 0\r\n\r\n";
        let (body_400, date_400) = split_curl_http_response(err_400);
        assert_eq!(body_400, "");
        assert_eq!(date_400, Some(1_797_611_862));
    }

    #[test]
    fn base64_and_resolved_ip_helpers_roundtrip_and_filter_fake_ip() {
        let raw = [0x12u8, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde];
        let std_b64 = b64_encode_std(&raw);
        assert_eq!(b64_decode_bytes(&std_b64).as_deref(), Some(&raw[..]));
        let url_b64 = b64url_nopad(&raw);
        assert!(!url_b64.contains('='));
        assert_eq!(b64_decode_bytes(&url_b64).as_deref(), Some(&raw[..]));

        assert!(!is_usable_resolved_ip("198.18.0.1".parse().unwrap()));
        assert!(!is_usable_resolved_ip("127.0.0.1".parse().unwrap()));
        assert!(!is_usable_resolved_ip("169.254.1.9".parse().unwrap()));
        assert!(!is_usable_resolved_ip("fe80::1".parse().unwrap()));
        assert!(is_usable_resolved_ip("192.168.1.50".parse().unwrap()));
        assert!(is_usable_resolved_ip("2001:db8::1".parse().unwrap()));
    }

    #[test]
    fn validate_host_cert_extracts_pubkey_on_libressl() {
        let generated = piulink_client_core::generate_client_identity(None, None).unwrap();
        let certs = piulink_client_core::certificates_from_pem(&generated.cert_pem).unwrap();
        let cert_b64 = b64_encode_std(certs[0].as_ref());

        let dir = std::env::temp_dir().join(format!(
            "piulink-host-cert-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let (pub_path, _) = validate_host_cert_and_extract_pubkey(&dir, &cert_b64, None).unwrap();
        assert!(pub_path.is_file());
        assert!(fs::read(&pub_path)
            .unwrap()
            .starts_with(b"-----BEGIN PUBLIC KEY-----"));

        let mismatch_dir = std::env::temp_dir().join(format!(
            "piulink-host-cert-mismatch-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&mismatch_dir).unwrap();
        let wrong = "0".repeat(64);
        assert!(validate_host_cert_and_extract_pubkey(&mismatch_dir, &cert_b64, Some(&wrong)).is_err());

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&mismatch_dir);
    }

    #[test]
    fn companion_lease_payload_matches_host_contract() {
        let payload = build_companion_lease_payload(
            "11111111-1111-4111-8111-111111111111",
            Some("\\\\.\\DISPLAY1"),
            150,
            true,
            Some("ABCD"),
        );
        assert_eq!(payload["requestId"], "11111111-1111-4111-8111-111111111111");
        assert_eq!(payload["exclusive"], false);
        assert_eq!(payload["deviceId"], "\\\\.\\DISPLAY1");
        assert_eq!(payload["gatherWindows"], true);
        assert_eq!(payload["scalePercent"], 150);
        assert_eq!(payload["accessPermit"], "ABCD");
        // Windows Host rejects a non-exclusive request that also carries dimensions.
        assert!(payload.get("width").is_none());
        assert!(payload.get("height").is_none());
        assert!(payload.get("fps").is_none());

        let untargeted = build_companion_lease_payload(
            "11111111-1111-4111-8111-111111111111",
            None,
            150,
            true,
            Some("ABCD"),
        );
        assert!(untargeted.get("deviceId").is_none());
        assert!(untargeted.get("gatherWindows").is_none());
        assert!(untargeted.get("scalePercent").is_none());
    }

    #[test]
    fn companion_display_picker_prefers_selected_physical_display() {
        let items = vec![
            CompanionDisplayItem {
                id: "vdd".into(),
                name: "Virtual".into(),
                width: 1920,
                height: 1080,
                refresh_rate: 60,
                is_virtual: true,
                is_primary: false,
                is_selected: true,
            },
            CompanionDisplayItem {
                id: "phys-2".into(),
                name: "Monitor 2".into(),
                width: 2560,
                height: 1440,
                refresh_rate: 144,
                is_virtual: false,
                is_primary: false,
                is_selected: false,
            },
            CompanionDisplayItem {
                id: "phys-1".into(),
                name: "Monitor 1".into(),
                width: 1920,
                height: 1080,
                refresh_rate: 60,
                is_virtual: false,
                is_primary: true,
                is_selected: false,
            },
        ];
        assert_eq!(pick_companion_display_id(&items, None).as_deref(), Some("phys-1"));
        assert_eq!(
            pick_companion_display_id(&items, Some("phys-2")).as_deref(),
            Some("phys-2")
        );
        // A stale preferred ID not in the inventory falls back to the picker.
        assert_eq!(
            pick_companion_display_id(&items, Some("gone")).as_deref(),
            Some("phys-1")
        );
        assert_eq!(pick_companion_display_id(&[], Some("phys-2")).as_deref(), Some("phys-2"));
    }

    #[test]
    fn stream_list_command_propagates_host_pin_and_host_id() {
        let pin = "ab".repeat(32);
        let (args, envs) =
            build_stream_list_args_and_env("127.0.0.1:48989", Some(&pin), Some("host-uuid-1"));
        assert_eq!(
            args,
            vec!["list", "127.0.0.1:48989", "--host-pin", &"AB".repeat(32)]
        );
        assert!(envs
            .iter()
            .any(|(k, v)| *k == "PIULINK_HOST_PIN" && v == &"AB".repeat(32)));
        assert!(envs
            .iter()
            .any(|(k, v)| *k == "PIULINK_HOST_ID" && v == "host-uuid-1"));
    }

    #[test]
    fn companion_display_tabs_preserve_stable_order_and_live_capture_state() {
        let inv = json!({
            "displays": [
                {
                    "captureIndex": 1,
                    "deviceId": r"\\.\DISPLAY2",
                    "name": "LG 27GP850",
                    "width": 2560,
                    "height": 1440,
                    "isPrimary": false,
                    "isVirtual": false,
                    "isSelected": true,
                    "sessionOutputKey": "22".repeat(32)
                },
                {
                    "captureIndex": 0,
                    "deviceId": r"\\.\DISPLAY1",
                    "name": "DELL U2723QE",
                    "width": 3840,
                    "height": 2160,
                    "isPrimary": true,
                    "isVirtual": false,
                    "isSelected": false,
                    "sessionOutputKey": "11".repeat(32)
                }
            ]
        });
        let sess = json!({
            "outputs": [
                {
                    "key": "11".repeat(32),
                    "name": "DELL U2723QE",
                    "active": true,
                    "captureAllowed": true,
                    "capture": true
                },
                {
                    "key": "22".repeat(32),
                    "name": "LG 27GP850",
                    "active": true,
                    "captureAllowed": true,
                    "capture": false
                },
                {
                    "key": "33".repeat(32),
                    "name": "Inactive Virtual",
                    "active": false,
                    "captureAllowed": false,
                    "capture": false
                }
            ]
        });

        let tabs = build_companion_display_tabs_from_json(&inv, Some(&sess), None, None);
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].index, 0);
        assert_eq!(tabs[0].id, r"\\.\DISPLAY1");
        assert_eq!(tabs[0].title, "1 · DELL U2723QE");
        assert!(tabs[0].is_primary);
        assert!(tabs[0].current);

        assert_eq!(tabs[1].index, 1);
        assert_eq!(tabs[1].id, r"\\.\DISPLAY2");
        assert_eq!(tabs[1].title, "2 · LG 27GP850");
        assert!(!tabs[1].is_primary);
        assert!(!tabs[1].current);

        let after_switch =
            build_companion_display_tabs_from_json(&inv, None, Some(r"\\.\DISPLAY2"), None);
        assert_eq!(after_switch[0].id, r"\\.\DISPLAY1");
        assert!(!after_switch[0].current);
        assert_eq!(after_switch[1].id, r"\\.\DISPLAY2");
        assert!(after_switch[1].current);
    }

    #[test]
    fn live_stream_ipc_roundtrips_select_display_and_set_displays() {
        let (tx, rx) = mpsc::channel::<String>();
        let mut server = LiveStreamIpc::start(move |line| {
            let _ = tx.send(line);
        })
        .expect("start LiveStreamIpc");
        let sender = server.command_sender();

        let mut client = UnixStream::connect(server.socket_path()).expect("connect client");
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        while !sender.is_connected() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(15));
        }
        assert!(sender.is_connected());

        client
            .write_all(
                b"{\"protocolVersion\":1,\"selectDisplay\":{\"displayIndex\":1,\"displayId\":\"disp-2\"}}\n",
            )
            .unwrap();
        client.flush().unwrap();

        let uplink = rx.recv_timeout(Duration::from_secs(2)).expect("receive selectDisplay");
        let parsed_up: Value = serde_json::from_str(&uplink).unwrap();
        assert_eq!(parsed_up["selectDisplay"]["displayIndex"], 1);
        assert_eq!(parsed_up["selectDisplay"]["displayId"], "disp-2");

        sender
            .send_command(&json!({
                "protocolVersion": 1,
                "command": "setDisplays",
                "switched": true,
                "displays": [
                    { "index": 0, "id": "disp-1", "title": "屏幕 1", "isPrimary": true, "current": false },
                    { "index": 1, "id": "disp-2", "title": "屏幕 2", "isPrimary": false, "current": true }
                ]
            }))
            .expect("send setDisplays");

        let mut reader = BufReader::new(client);
        let mut downlink = String::new();
        reader.read_line(&mut downlink).expect("read setDisplays");
        let parsed_down: Value = serde_json::from_str(downlink.trim()).unwrap();
        assert_eq!(parsed_down["command"], "setDisplays");
        assert_eq!(parsed_down["switched"], true);
        assert_eq!(parsed_down["displays"].as_array().unwrap().len(), 2);

        server.stop();
    }
}
