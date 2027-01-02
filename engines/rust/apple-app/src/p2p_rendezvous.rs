use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::io::{BufRead, BufReader};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct DirectoryJob {
    ticket: String,
    offer: PunchOffer,
}

#[derive(Deserialize)]
struct PunchOffer {
    id: String,
    time: i64,
    wrapped: String,
    cert: String,
    signature: String,
}

pub struct P2pRendezvousRunner {
    stops: Vec<Arc<AtomicBool>>,
    handles: Vec<JoinHandle<()>>,
}

impl P2pRendezvousRunner {
    pub fn start(
        service_bases: Vec<String>,
        host_id: String,
        owner: String,
        profile_dir: PathBuf,
        direct_bin: Option<PathBuf>,
        host_key: String,
        lan_hints: String,
    ) -> Self {
        Self::start_with_file_tunnels(service_bases, host_id, owner, profile_dir, direct_bin,
                                      host_key, lan_hints, None)
    }

    pub(crate) fn start_with_file_tunnels(
        service_bases: Vec<String>,
        host_id: String,
        owner: String,
        profile_dir: PathBuf,
        direct_bin: Option<PathBuf>,
        host_key: String,
        lan_hints: String,
        files: Option<FileTunnelIpc>,
    ) -> Self {
        let bases = crate::state::normalize_rendezvous_server_list(&service_bases);
        let mut stops = Vec::with_capacity(bases.len());
        let mut handles = Vec::with_capacity(bases.len());
        for service_base in bases {
            let stop = Arc::new(AtomicBool::new(false));
            let stop_bg = Arc::clone(&stop);
            let host_id_bg = host_id.clone();
            let owner_bg = owner.clone();
            let profile_dir_bg = profile_dir.clone();
            let direct_bin_bg = direct_bin.clone();
            let host_key_bg = host_key.clone();
            let lan_hints_bg = lan_hints.clone();
            let files_bg = files.clone();
            let handle = thread::spawn(move || {
                run_loop(
                    stop_bg,
                    service_base,
                    host_id_bg,
                    owner_bg,
                    profile_dir_bg,
                    direct_bin_bg,
                    host_key_bg,
                    lan_hints_bg,
                    files_bg,
                );
            });
            stops.push(stop);
            handles.push(handle);
        }
        Self { stops, handles }
    }

    pub fn stop(&mut self) {
        for flag in &self.stops {
            flag.store(true, Ordering::Relaxed);
        }
        // Allow polls to cancel and reap their children even during application exit.
        // Bound the wait across all workers in case a separate DNS lookup stalls.
        let deadline = Instant::now() + Duration::from_millis(600);
        while self.handles.iter().any(|h| !h.is_finished()) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        for handle in self.handles.drain(..) {
            if handle.is_finished() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for P2pRendezvousRunner {
    fn drop(&mut self) {
        self.stop();
    }
}

fn read_host_cert_base64(profile_dir: &PathBuf) -> Option<String> {
    let pem = fs::read_to_string(profile_dir.join("host.pem")).ok()?;
    let mut b64 = String::new();
    let mut inside = false;
    for line in pem.lines() {
        let trimmed = line.trim();
        if trimmed == "-----BEGIN CERTIFICATE-----" {
            inside = true;
            continue;
        }
        if trimmed == "-----END CERTIFICATE-----" {
            break;
        }
        if inside {
            b64.push_str(trimmed);
        }
    }
    if b64.is_empty() {
        None
    } else {
        Some(b64)
    }
}

struct DirectBypassCache {
    phys_iface: Option<String>,
    host: String,
    port: u16,
    resolved_ip: Option<String>,
    resolved_at: Option<Instant>,
    consecutive_failures: u32,
}

impl DirectBypassCache {
    fn from_base_url(url: &str) -> Self {
        let (host, port) = parse_https_host_port(url).unwrap_or(("47.93.41.226".into(), 8443));
        Self {
            phys_iface: detect_physical_default_interface(),
            host,
            port,
            resolved_ip: None,
            resolved_at: None,
            consecutive_failures: 0,
        }
    }

    fn resolve_override(&mut self) -> Option<(String, Option<String>)> {
        let iface = self.phys_iface.clone()?;
        if self.host.parse::<std::net::IpAddr>().is_ok() {
            return Some((iface, None));
        }
        let stale = self
            .resolved_at
            .map(|t| t.elapsed() >= Duration::from_secs(300))
            .unwrap_or(true);
        if stale || self.resolved_ip.is_none() {
            if let Some(ip) = resolve_ipv4_via_doh(&iface, &self.host) {
                self.resolved_ip = Some(ip);
                self.resolved_at = Some(Instant::now());
                self.consecutive_failures = 0;
            }
        }
        let ip = self.resolved_ip.clone()?;
        Some((iface, Some(format!("{}:{}:{}", self.host, self.port, ip))))
    }

    fn note_success(&mut self) {
        self.consecutive_failures = 0;
    }

    fn note_failure(&mut self) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures >= 2 {
            self.resolved_ip = None;
            self.resolved_at = None;
            self.phys_iface = detect_physical_default_interface();
            self.consecutive_failures = 0;
        }
    }
}

fn parse_https_host_port(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let authority = rest.split('/').next()?;
    if authority.is_empty() {
        return None;
    }
    if let Some(after_open) = authority.strip_prefix('[') {
        let (host, trailing) = after_open.split_once(']')?;
        if host.is_empty() {
            return None;
        }
        if trailing.is_empty() {
            return Some((host.to_string(), 443));
        }
        let port_str = trailing.strip_prefix(':')?;
        let port = port_str.parse::<u16>().ok()?;
        return Some((host.to_string(), port));
    }
    if let Some((h, p)) = authority.rsplit_once(':') {
        if h.is_empty() {
            return None;
        }
        let port = p.parse::<u16>().ok()?;
        Some((h.to_string(), port))
    } else {
        Some((authority.to_string(), 443))
    }
}

pub(crate) fn is_excluded_apple_iface(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.is_empty()
        || [
            "lo", "utun", "tun", "tap", "awdl", "llw", "anpi", "bridge", "vmenet", "vmnet",
            "feth", "gif", "stf", "xhc", "ipsec", "wg", "zt",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
}

fn is_public_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            !v4.is_private()
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_broadcast()
                && !v4.is_documentation()
                && !v4.is_multicast()
                && !v4.is_unspecified()
                && !(o[0] == 100 && (64..=127).contains(&o[1]))
                && !(o[0] == 198 && (o[1] == 18 || o[1] == 19))
        }
        std::net::IpAddr::V6(v6) => {
            v6.to_ipv4_mapped().is_none() && (v6.segments()[0] & 0xe000) == 0x2000
        }
    }
}

fn detect_physical_default_interface() -> Option<String> {
    let out = Command::new("/sbin/route")
        .args(["-n", "get", "default"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(iface) = trimmed.strip_prefix("interface:") {
            let name = iface.trim();
            if !is_excluded_apple_iface(name) {
                return Some(name.to_string());
            }
        }
    }
    None
}

fn is_valid_rfc1123_hostname(host: &str) -> bool {
    let trimmed = host.trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 253 {
        return false;
    }
    trimmed.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    })
}

fn resolve_ipv4_via_doh(iface: &str, host: &str) -> Option<String> {
    if !is_valid_rfc1123_hostname(host) {
        return None;
    }
    let doh_url = format!("https://223.5.5.5/resolve?name={host}&type=A");
    let out = Command::new("/usr/bin/curl")
        .args([
            "-sS",
            "--noproxy",
            "*",
            "--interface",
            iface,
            "--connect-timeout",
            "4",
            "--max-time",
            "5",
            "-H",
            "accept: application/dns-json",
            &doh_url,
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val: Value = serde_json::from_slice(&out.stdout).ok()?;
    let answers = val.get("Answer")?.as_array()?;
    for ans in answers {
        if ans.get("type").and_then(|v| v.as_u64()) == Some(1) {
            if let Some(ip) = ans.get("data").and_then(|v| v.as_str()) {
                let ip = ip.trim();
                if !ip.is_empty() && !ip.starts_with("198.18.") && !ip.starts_with("198.19.") {
                    return Some(ip.to_string());
                }
            }
        }
    }
    None
}

fn parse_http_date_unix(value: &str) -> Option<i64> {
    let parts: Vec<&str> = value.split_whitespace().collect();
    if parts.len() != 6 || parts[5] != "GMT" {
        return None;
    }
    let day: i64 = parts[1].parse().ok()?;
    let month: i64 = match parts[2] {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts[3].parse().ok()?;
    let mut hms = parts[4].split(':');
    let hour: i64 = hms.next()?.parse().ok()?;
    let min: i64 = hms.next()?.parse().ok()?;
    let sec: i64 = hms.next()?.parse().ok()?;
    if hms.next().is_some()
        || !(1..=31).contains(&day)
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

fn truncate_utf8_with_ellipsis(out: &mut String, max_bytes: usize) {
    if out.len() <= max_bytes {
        return;
    }
    let target = max_bytes.saturating_sub(3);
    let mut cut = target.min(out.len());
    while cut > 0 && !out.is_char_boundary(cut) {
        cut -= 1;
    }
    out.truncate(cut);
    out.push_str("...");
}

fn summarize_curl_stderr(stderr: &str) -> String {
    let preferred = stderr
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("curl:"))
        .or_else(|| stderr.lines().map(str::trim).find(|line| !line.is_empty()));
    let mut out = preferred.unwrap_or("unknown curl error").to_owned();
    truncate_utf8_with_ellipsis(&mut out, 240);
    out
}

fn failure_backoff_duration(consecutive_failures: u32) -> Duration {
    let shift = consecutive_failures.saturating_sub(1).min(4);
    let secs = (5u64 << shift).min(60);
    Duration::from_secs(secs)
}

fn sleep_interruptible(stop: &AtomicBool, total: Duration) {
    let deadline = Instant::now() + total;
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let step = (deadline - now).min(Duration::from_millis(250));
        thread::sleep(step);
    }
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

// Drain both pipes concurrently. Polling only the child without reading can
// deadlock on a large response, and wait_with_output alone blocks cancellation.
fn wait_for_poll(mut child: Child, stop: &AtomicBool) -> Option<std::process::Output> {
    let mut stdout = child.stdout.take()?;
    let mut stderr = child.stderr.take()?;
    thread::scope(|scope| {
        let read_out = scope.spawn(move || {
            let mut out = Vec::new();
            stdout.read_to_end(&mut out).map(|_| out)
        });
        let read_err = scope.spawn(move || {
            let mut err = Vec::new();
            stderr.read_to_end(&mut err).map(|_| err)
        });
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if !stop.load(Ordering::Relaxed) => thread::sleep(Duration::from_millis(50)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let out = read_out.join().ok()?.ok()?;
        let err = read_err.join().ok()?.ok()?;
        Some(std::process::Output { status: status?, stdout: out, stderr: err })
    })
}

fn curl_post_json_once(
    url: &str,
    owner: &str,
    payload: &str,
    extra_headers: &[(&str, &str)],
    timeout_secs: u64,
    bypass: Option<(&str, Option<&str>)>,
    stop: &AtomicBool,
) -> Option<(u16, String, Option<i64>)> {
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    let escaped_payload = escape_curl_config_value(payload)?;
    let escaped_owner = escape_curl_config_value(owner)?;
    let mut cmd = Command::new("/usr/bin/curl");
    cmd.arg("-sS")
        .arg("--http1.1")
        .arg("--connect-timeout")
        .arg("8")
        .arg("--max-time")
        .arg(timeout_secs.to_string());
    if let Some((iface, resolve_entry)) = bypass {
        cmd.arg("--noproxy")
            .arg("*")
            .arg("--interface")
            .arg(iface);
        if let Some(entry) = resolve_entry {
            cmd.arg("--resolve").arg(entry);
        }
    }
    cmd.arg("-X")
        .arg("POST")
        .arg("--config")
        .arg("-")
        .arg("-H")
        .arg("Content-Type: application/json")
        .arg("-w")
        .arg("\n__STATUS:%{http_code}\n__DATE:%header{date}");
    for (k, v) in extra_headers {
        cmd.arg("-H").arg(format!("{k}: {v}"));
    }
    cmd.arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let cfg = format!("header = \"Authorization: Bearer {escaped_owner}\"\ndata-binary = \"{escaped_payload}\"\n");
        if stdin.write_all(cfg.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
    }
    let out = wait_for_poll(child, stop)?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        p2p_log(&format!("curl failed ({url}): {}", summarize_curl_stderr(&err)));
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (body_and_status, date_part) = match text.rsplit_once("\n__DATE:") {
        Some((prefix, date_str)) => (prefix, parse_http_date_unix(date_str.trim())),
        None => (text.as_ref(), None),
    };
    let (body_part, status_part) = body_and_status.rsplit_once("\n__STATUS:")?;
    let code = status_part.trim().parse::<u16>().ok()?;
    Some((code, body_part.to_owned(), date_part))
}

fn curl_post_json(
    url: &str,
    owner: &str,
    body: &Value,
    extra_headers: &[(&str, &str)],
    timeout_secs: u64,
    bypass_cache: &mut DirectBypassCache,
    stop: &AtomicBool,
) -> Option<(u16, String, Option<i64>)> {
    let payload = serde_json::to_string(body).ok()?;
    if let Some((iface, resolve_entry)) = bypass_cache.resolve_override() {
        if let Some(res) = curl_post_json_once(
            url,
            owner,
            &payload,
            extra_headers,
            timeout_secs,
            Some((&iface, resolve_entry.as_deref())),
            stop,
        ) {
            bypass_cache.note_success();
            return Some(res);
        }
        bypass_cache.note_failure();
    }
    curl_post_json_once(url, owner, &payload, extra_headers, timeout_secs, None, stop)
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
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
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

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn is_candidate_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            if v4.is_loopback() || v4.is_link_local() || v4.is_unspecified() || v4.is_multicast() {
                return false;
            }
            let b = v4.octets();
            // Reject Clash/TUN fake-IP 198.18.0.0/15 and 0.0.0.0/8 / multicast+reserved.
            !(b[0] == 198 && (b[1] == 18 || b[1] == 19)) && b[0] > 0 && b[0] < 224
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_candidate_ip(std::net::IpAddr::V4(v4));
            }
            if v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() {
                return false;
            }
            let first = v6.segments()[0];
            // Accept global unicast (2000::/3) or unique local (fc00::/7); reject fe80::/10.
            (first & 0xe000) == 0x2000 || (first & 0xfe00) == 0xfc00
        }
    }
}

fn parse_ifconfig_candidate_ips(text: &str) -> Vec<String> {
    struct IfaceBlock {
        name: String,
        eligible: bool,
        inactive: bool,
        addrs: Vec<String>,
    }

    let mut blocks: Vec<IfaceBlock> = Vec::new();
    let mut current: Option<IfaceBlock> = None;

    for line in text.lines() {
        if !line.starts_with(char::is_whitespace) {
            if let Some((raw_name, rest)) = line.split_once(':') {
                if let Some(prev) = current.take() {
                    if prev.eligible && !prev.inactive && !prev.addrs.is_empty() {
                        blocks.push(prev);
                    }
                }
                let name = raw_name.trim().to_owned();
                let flags_eligible = if let (Some(lt), Some(gt)) = (rest.find('<'), rest.find('>'))
                {
                    if lt < gt {
                        let flags = &rest[lt + 1..gt];
                        let is_up = flags.split(',').any(|f| f.trim() == "UP");
                        let is_loop = flags.split(',').any(|f| f.trim() == "LOOPBACK");
                        is_up && !is_loop
                    } else {
                        !rest.contains("LOOPBACK")
                    }
                } else {
                    !rest.contains("LOOPBACK")
                };
                current = Some(IfaceBlock {
                    eligible: flags_eligible && !is_excluded_apple_iface(&name),
                    name,
                    inactive: false,
                    addrs: Vec::new(),
                });
                continue;
            }
        }

        let Some(ref mut block) = current else {
            continue;
        };
        if !block.eligible {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case("status: inactive") {
            block.inactive = true;
            continue;
        }
        let addr_token = if let Some(rest) = trimmed.strip_prefix("inet ") {
            rest.split_whitespace().next()
        } else if let Some(rest) = trimmed.strip_prefix("inet6 ") {
            if rest.split_whitespace().any(|flag| flag.eq_ignore_ascii_case("deprecated")) {
                continue;
            }
            rest.split_whitespace().next()
        } else {
            None
        };
        let Some(token) = addr_token else {
            continue;
        };
        if token.contains('%') {
            continue;
        }
        if let Ok(ip) = token.parse::<std::net::IpAddr>() {
            let is_ppp = block.name.to_ascii_lowercase().starts_with("ppp");
            let allowed = if is_ppp {
                is_public_ip(ip)
            } else {
                is_candidate_ip(ip)
            };
            if allowed {
                let s = ip.to_string();
                if !block.addrs.contains(&s) {
                    block.addrs.push(s);
                }
            }
        }
    }
    if let Some(prev) = current {
        if prev.eligible && !prev.inactive && !prev.addrs.is_empty() {
            blocks.push(prev);
        }
    }

    blocks.sort_by_key(|b| {
        if b.name.to_ascii_lowercase().starts_with("en") {
            0u8
        } else {
            1u8
        }
    });

    let mut out = Vec::new();
    for block in blocks {
        for addr in block.addrs {
            if !out.contains(&addr) {
                out.push(addr);
                if out.len() >= 12 {
                    return out;
                }
            }
        }
    }
    out
}

fn collect_local_candidate_ips() -> Vec<String> {
    if let Ok(out) = Command::new("/sbin/ifconfig").output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            return parse_ifconfig_candidate_ips(&text);
        }
    }
    Vec::new()
}

fn compute_invite_room(owner: &str, host_id: &str) -> Option<String> {
    let parsed_id = uuid::Uuid::parse_str(host_id.trim()).ok()?;
    let input = format!("{owner}\n{}", parsed_id.hyphenated());
    let mut child = Command::new("/usr/bin/openssl")
        .args(["dgst", "-sha256", "-binary"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(input.as_bytes()).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() || out.stdout.len() != 32 {
        return None;
    }
    let mut hex = String::with_capacity(64);
    for b in out.stdout {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Some(hex)
}

fn verify_offer_signature(offer: &PunchOffer, room: &str) -> bool {
    use rsa::pkcs1v15::{Signature, VerifyingKey};
    use rsa::pkcs8::DecodePublicKey;
    use rsa::signature::Verifier;
    use rsa::RsaPublicKey;
    use sha2::Sha256;

    if offer.id.len() != 32 || !offer.id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    if offer.cert.is_empty() || offer.signature.is_empty() || room.len() != 64 {
        return false;
    }
    let Some(cert_der) = b64_decode_bytes(&offer.cert) else {
        return false;
    };
    let Some(sig_bytes) = b64_decode_bytes(&offer.signature) else {
        return false;
    };
    let Ok((rest, parsed)) = x509_parser::parse_x509_certificate(&cert_der) else {
        return false;
    };
    if !rest.is_empty() {
        return false;
    }
    let Ok(pub_key) = RsaPublicKey::from_public_key_der(parsed.public_key().raw) else {
        return false;
    };
    let Ok(sig) = Signature::try_from(sig_bytes.as_slice()) else {
        return false;
    };
    let signed_payload = format!(
        "piulink-punch-v2\n{room}\n{}\n{}\n{}",
        offer.id, offer.time, offer.wrapped
    );
    let verifying_key = VerifyingKey::<Sha256>::new(pub_key);
    verifying_key.verify(signed_payload.as_bytes(), &sig).is_ok()
}

fn decrypt_offer_secret(profile_dir: &PathBuf, wrapped_b64: &str) -> Option<Vec<u8>> {
    let key_path = profile_dir.join("host-key.pem");
    if !key_path.is_file() {
        return None;
    }
    let cipher = b64_decode_bytes(wrapped_b64)?;
    let mut child = Command::new("/usr/bin/openssl")
        .arg("pkeyutl")
        .arg("-decrypt")
        .arg("-inkey")
        .arg(&key_path)
        .arg("-pkeyopt")
        .arg("rsa_padding_mode:oaep")
        .arg("-pkeyopt")
        .arg("rsa_oaep_md:sha256")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&cipher);
    }
    let out = child.wait_with_output().ok()?;
    if out.status.success() && out.stdout.len() == 32 {
        Some(out.stdout)
    } else {
        None
    }
}

fn p2p_log(msg: &str) {
    crate::mac_runtime::append_disk_log("host.log", &format!("[p2p] {msg}"));
}

fn format_lan_hint_addr(addr: &str) -> String {
    let trimmed = addr.trim();
    if trimmed.contains(':') && !trimmed.starts_with('[') {
        format!("[{trimmed}]")
    } else {
        trimmed.to_string()
    }
}

fn format_lan_hints(addresses: &[String]) -> String {
    const MAX_HINTS: usize = 4;
    const MAX_BYTES: usize = 192;
    let mut seen: Vec<String> = Vec::with_capacity(MAX_HINTS);
    let mut out = String::new();
    for addr in addresses {
        let trimmed = addr.trim();
        if trimmed.is_empty() {
            continue;
        }
        let formatted = format_lan_hint_addr(trimmed);
        if seen.contains(&formatted) {
            continue;
        }
        let extra = if out.is_empty() {
            formatted.len()
        } else {
            1 + formatted.len()
        };
        if out.len() + extra > MAX_BYTES {
            continue;
        }
        if !out.is_empty() {
            out.push('~');
        }
        out.push_str(&formatted);
        seen.push(formatted);
        if seen.len() == MAX_HINTS {
            break;
        }
    }
    out
}

type FileTunnelCommand = dyn Fn(&str, &Value) -> Option<Value> + Send + Sync;

#[derive(Clone)]
pub(crate) struct FileTunnelIpc {
    invite: String,
    command: Arc<FileTunnelCommand>,
}

impl FileTunnelIpc {
    pub(crate) fn new(
        invite: String,
        command: impl Fn(&str, &Value) -> Option<Value> + Send + Sync + 'static,
    ) -> Self {
        Self { invite, command: Arc::new(command) }
    }

    // Called only for a verified offer. The Host binds each receiver to the DER
    // certificate digest, its own active invite and this child generation.
    fn open(&self, cert: &str) -> Option<DirectFileRoute> {
        use sha2::{Digest, Sha256};
        let der = b64_decode_bytes(cert)?;
        let payload = json!({
            "inviteId": self.invite,
            "routeId": uuid::Uuid::new_v4().to_string(),
            "peerFingerprint": format!("{:x}", Sha256::digest(&der)),
        });
        let mut route = DirectFileRoute {
            command: self.command.clone(),
            payload,
            private_port: 0,
            saw_ready: false,
        };
        // Even a timeout may have created a receiver. Drop removes it by route ID.
        let reply = (self.command)("file-tunnel-open", &route.payload)?;
        if reply["ok"] != true { return None; }
        route.private_port = private_file_port(&reply["port"])?;
        Some(route)
    }
}

fn private_file_port(value: &Value) -> Option<u16> {
    let port = u16::try_from(value.as_u64()?).ok()?;
    (port >= 1024 && !matches!(port, 48011 | 48012 | 48013 | 48984 | 48989 | 49010))
        .then_some(port)
}

struct DirectFileRoute {
    command: Arc<FileTunnelCommand>,
    payload: Value,
    private_port: u16,
    saw_ready: bool,
}

impl DirectFileRoute {
    fn handle_line(&mut self, line: &str) {
        if self.saw_ready { return; }
        let Ok(event) = serde_json::from_str::<Value>(line) else { return; };
        if event["type"] != "ready" { return; }
        self.saw_ready = true;
        if event["reverseFileTransfer"] != true { return; }
        let Some(port) = private_file_port(&event["fileTransferPort"]) else { return; };
        if port == self.private_port { return; }
        let mut registration = self.payload.clone();
        registration["port"] = json!(port);
        if !(self.command)("file-tunnel-register", &registration)
            .is_some_and(|reply| reply["ok"] == true)
        {
            p2p_log("reverse file route registration declined");
        }
    }
}

impl Drop for DirectFileRoute {
    fn drop(&mut self) {
        let _ = (self.command)("file-tunnel-remove", &self.payload);
    }
}

struct ActiveDirectChild {
    cert_fingerprint: String,
    child: Child,
    stdin: Option<ChildStdin>,
}

fn normalize_cert_fingerprint(cert: &str) -> String {
    cert.chars().filter(|c| !c.is_whitespace()).collect()
}

fn evict_children_for_cert(active_children: &mut Vec<ActiveDirectChild>, cert_fp: &str) -> usize {
    if cert_fp.is_empty() {
        return 0;
    }
    let mut evicted = 0usize;
    let mut kept = Vec::with_capacity(active_children.len());
    for mut entry in active_children.drain(..) {
        if entry.cert_fingerprint == cert_fp {
            drop(entry.stdin.take());
            let _ = entry.child.kill();
            let _ = entry.child.wait();
            evicted += 1;
        } else {
            kept.push(entry);
        }
    }
    *active_children = kept;
    evicted
}

fn run_loop(
    stop: Arc<AtomicBool>,
    service_base: String,
    host_id: String,
    owner: String,
    profile_dir: PathBuf,
    direct_bin: Option<PathBuf>,
    host_key: String,
    lan_hints: String,
    files: Option<FileTunnelIpc>,
) {
    let base = if service_base.ends_with('/') {
        service_base
    } else {
        format!("{service_base}/")
    };
    let publish_url = format!("{base}v1/publish");
    let poll_url = format!("{base}v2/host");
    let remote_code = piulink_tunnel::mobile_compat::derive_remote_code(&host_id);
    let mut bypass_cache = DirectBypassCache::from_base_url(&base);
    let mut last_publish = Instant::now() - Duration::from_secs(60);
    let mut consecutive_failures: u32 = 0;
    let mut active_children: Vec<ActiveDirectChild> = Vec::new();
    let mut seen_offers: Vec<String> = Vec::new();
    p2p_log(&format!(
        "runner started server={base} host_id={host_id} direct_bin={}",
        direct_bin.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "NONE".into())
    ));

    while !stop.load(Ordering::Relaxed) {
        active_children.retain_mut(|entry| matches!(entry.child.try_wait(), Ok(None)));

        if last_publish.elapsed() >= Duration::from_secs(60) {
            let addresses = collect_local_candidate_ips();
            let effective_lan_hints = if !lan_hints.is_empty() {
                lan_hints.clone()
            } else {
                format_lan_hints(&addresses)
            };
            let body = json!({
                "hostId": host_id,
                "addresses": addresses,
                "remoteCode": remote_code,
                "hostKey": host_key,
                "lanHints": effective_lan_hints,
            });
            match curl_post_json(&publish_url, &owner, &body, &[], 12, &mut bypass_cache, &stop) {
                Some((code, _, _)) if (200..300).contains(&code) => {
                    last_publish = Instant::now();
                }
                Some((code, resp, _)) => {
                    p2p_log(&format!("publish failed server={base} HTTP {code}: {}", resp.trim()));
                }
                None => {
                    p2p_log(&format!("publish failed server={base} (curl error/timeout)"));
                }
            }
            if stop.load(Ordering::Relaxed) {
                break;
            }
        }

        let Some(cert_b64) = read_host_cert_base64(&profile_dir) else {
            thread::sleep(Duration::from_secs(2));
            continue;
        };
        let poll_body = json!({ "hostId": host_id, "cert": cert_b64 });
        let at_capacity = active_children.len() >= 4;
        // Use 25s long-poll so offers arrive immediately without paying a fresh TLS handshake every 2s.
        let headers: [(&str, &str); 2] = if at_capacity {
            [
                ("X-PiuLink-Host-Busy", "1"),
                ("X-PiuLink-Public-Direct", "enabled"),
            ]
        } else {
            [
                ("Prefer", "wait=25"),
                ("X-PiuLink-Public-Direct", "enabled"),
            ]
        };
        let poll_started = Instant::now();
        let poll_reply = curl_post_json(&poll_url, &owner, &poll_body, &headers, 35, &mut bypass_cache, &stop);
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if let Some((200, text, server_now)) = poll_reply {
            consecutive_failures = 0;
            if let Ok(job) = serde_json::from_str::<DirectoryJob>(&text) {
                let now = server_now.unwrap_or_else(|| {
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0)
                });
                if job.offer.id.len() == 32
                    && job.offer.id.bytes().all(|b| b.is_ascii_hexdigit())
                    && !job.offer.cert.is_empty()
                    && !job.offer.signature.is_empty()
                    && job.offer.time >= now - 65
                    && job.offer.time <= now + 45
                    && !seen_offers.contains(&job.offer.id)
                {
                    if seen_offers.len() >= 128 {
                        seen_offers.remove(0);
                    }
                    seen_offers.push(job.offer.id.clone());
                    let Some(room) = compute_invite_room(&owner, &host_id) else {
                        p2p_log(&format!("rejected offer {}: could not compute invite room", job.offer.id));
                        continue;
                    };
                    if !verify_offer_signature(&job.offer, &room) {
                        p2p_log(&format!("rejected offer {}: signature verification failed", job.offer.id));
                        continue;
                    }
                    // Evict any stale piulink-direct child belonging to the same client
                    // certificate before checking capacity so retries from the same device
                    // never exhaust all 4 slots and lock out the host with HTTP 429.
                    let client_cert_fp = normalize_cert_fingerprint(&job.offer.cert);
                    let evicted = evict_children_for_cert(&mut active_children, &client_cert_fp);
                    if evicted > 0 {
                        p2p_log(&format!(
                            "evicted {evicted} stale piulink-direct child(ren) for same client cert before offer {}",
                            job.offer.id
                        ));
                    }
                    if active_children.len() >= 4 {
                        p2p_log(&format!(
                            "skipping offer {}: all 4 direct tunnel slots occupied by distinct clients",
                            job.offer.id
                        ));
                        continue;
                    }
                    p2p_log(&format!("received verified punch offer id={} server={base}", job.offer.id));
                    match (direct_bin.as_ref(), decrypt_offer_secret(&profile_dir, &job.offer.wrapped)) {
                        (Some(bin), Some(secret)) => {
                            if stop.load(Ordering::Relaxed) {
                                break;
                            }
                            let mut route = files.as_ref().and_then(|ipc| ipc.open(&job.offer.cert));
                            if stop.load(Ordering::Relaxed) { break; }
                            let mut cfg = json!({
                                "role": "host",
                                "clientId": "host",
                                "privateCompanion": true,
                                "reverseFileTransfer": false,
                                "tcpPorts": [48984, 48989, 49010, 48011],
                                "lease": {
                                    "serviceBase": base,
                                    "leaseId": job.offer.id,
                                    "ticket": job.ticket,
                                    "transportKey": b64url_nopad(&secret),
                                    "sourceClientId": "source",
                                    "hostClientId": "host",
                                }
                            });
                            if let Some(ref receiver) = route {
                                cfg["privateFileTransferPort"] = json!(receiver.private_port);
                                cfg["reverseFileTransfer"] = json!(true);
                                cfg["tcpPorts"] = json!([48984, 48989, 49010, 48011, 48012]);
                            }
                            match Command::new(bin)
                                .stdin(Stdio::piped())
                                .stdout(Stdio::piped())
                                .stderr(Stdio::piped())
                                .spawn()
                            {
                                Ok(mut child) => {
                                    let mut stdin_keep = child.stdin.take();
                                    if let Some(ref mut stdin) = stdin_keep {
                                        let _ = writeln!(stdin, "{cfg}");
                                        let _ = stdin.flush();
                                    }
                                    if let Some(out) = child.stdout.take() {
                                        thread::spawn(move || {
                                            for line in BufReader::new(out).lines().map_while(Result::ok) {
                                                if let Some(ref mut files) = route {
                                                    files.handle_line(&line);
                                                }
                                                // Do not copy the child's peer address or payload to disk.
                                            }
                                        });
                                    }
                                    if let Some(err) = child.stderr.take() {
                                        thread::spawn(move || {
                                            for line in BufReader::new(err).lines().map_while(Result::ok) {
                                                p2p_log(&format!("direct[err]: {line}"));
                                            }
                                        });
                                    }
                                    p2p_log(&format!("spawned piulink-direct pid={} for offer {} server={base}", child.id(), job.offer.id));
                                    active_children.push(ActiveDirectChild {
                                        cert_fingerprint: client_cert_fp,
                                        child,
                                        stdin: stdin_keep,
                                    });
                                }
                                Err(e) => {
                                    p2p_log(&format!("failed to spawn piulink-direct: {e}"));
                                }
                            }
                        }
                        (None, _) => p2p_log("direct_bin missing; cannot spawn piulink-direct"),
                        (_, None) => p2p_log(&format!("failed to decrypt offer secret for {}", job.offer.id)),
                    }
                }
            }
        } else if at_capacity {
            consecutive_failures = 0;
            sleep_interruptible(&stop, Duration::from_secs(10));
        } else if matches!(poll_reply, Some((204, ..))) {
            // Empty long polls are successful. Only throttle immediate responses.
            consecutive_failures = 0;
            sleep_interruptible(&stop, Duration::from_millis(250).saturating_sub(poll_started.elapsed()));
        } else {
            consecutive_failures = consecutive_failures.saturating_add(1);
            let delay = if poll_started.elapsed() < Duration::from_secs(2) {
                failure_backoff_duration(consecutive_failures)
            } else {
                Duration::from_millis(2500)
            };
            sleep_interruptible(&stop, delay);
        }
    }

    for mut entry in active_children {
        drop(entry.stdin.take());
        let _ = entry.child.kill();
        let _ = entry.child.wait();
    }
    p2p_log(&format!("runner stopped server={base}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_file_ready_binds_once_and_removes_the_same_owner_and_route() {
        use std::sync::Mutex;
        let calls = Arc::new(Mutex::new(Vec::new()));
        let captured = calls.clone();
        let invite = uuid::Uuid::new_v4().to_string();
        let ipc = FileTunnelIpc::new(invite.clone(), move |cmd, payload| {
            captured.lock().unwrap().push((cmd.to_owned(), payload.clone()));
            Some(json!({"ok": true, "port": 53001}))
        });
        let mut route = ipc.open("YWJj").unwrap();
        assert_eq!(route.private_port, 53001);
        route.handle_line(r#"{"type":"stats","fileTransferPort":53004}"#);
        route.handle_line(r#"{"type":"ready","reverseFileTransfer":true,"fileTransferPort":53002}"#);
        route.handle_line(r#"{"type":"ready","reverseFileTransfer":true,"fileTransferPort":53003}"#);
        drop(route);
        let guard = calls.lock().unwrap();
        assert_eq!(guard.len(), 3);
        assert_eq!(guard[0].0, "file-tunnel-open");
        assert_eq!(guard[1].0, "file-tunnel-register");
        assert_eq!(guard[2].0, "file-tunnel-remove");
        assert_eq!(guard[0].1, guard[2].1);
        assert_eq!(guard[0].1["inviteId"], invite);
        assert_eq!(guard[0].1["peerFingerprint"], "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let mut expected = guard[0].1.clone();
        expected["port"] = json!(53002);
        assert_eq!(guard[1].1, expected);
    }

    #[test]
    fn direct_file_ready_never_uses_a_guessed_or_reserved_port() {
        let ipc = FileTunnelIpc::new(uuid::Uuid::new_v4().to_string(), |cmd, _| {
            assert_ne!(cmd, "file-tunnel-register");
            Some(json!({"ok":true,"port":53001}))
        });
        for port in [json!(null), json!(false), json!(0), json!(22), json!(48012),
                     json!(48013), json!(53001), json!(65536), json!("53002")] {
            let mut route = ipc.open("YWJj").unwrap();
            route.handle_line(&json!({"type":"ready","reverseFileTransfer":true,"fileTransferPort":port}).to_string());
        }
        let mut route = ipc.open("YWJj").unwrap();
        route.handle_line(r#"{"type":"ready","reverseFileTransfer":false,"fileTransferPort":53002}"#);
        let denied = FileTunnelIpc::new(uuid::Uuid::new_v4().to_string(), |cmd, _| {
            assert_ne!(cmd, "file-tunnel-register");
            Some(json!({"ok":false,"error":"invitation_inactive"}))
        });
        assert!(denied.open("YWJj").is_none());
    }

    #[test]
    fn parse_https_host_port_handles_ipv6_ipv4_and_hostnames() {
        assert_eq!(
            parse_https_host_port("https://[2001:db8::1]:8443/piulink/"),
            Some(("2001:db8::1".to_owned(), 8443))
        );
        assert_eq!(
            parse_https_host_port("https://[2001:db8::1]/piulink/"),
            Some(("2001:db8::1".to_owned(), 443))
        );
        assert_eq!(
            parse_https_host_port("https://47.93.41.226:8443/piulink/"),
            Some(("47.93.41.226".to_owned(), 8443))
        );
        assert_eq!(
            parse_https_host_port("https://atipiu.org/piulink/"),
            Some(("atipiu.org".to_owned(), 443))
        );
        assert_eq!(parse_https_host_port("https://[2001:db8::1/piulink/"), None);
        assert_eq!(parse_https_host_port("https://[]/piulink/"), None);
        assert_eq!(parse_https_host_port("http://atipiu.org:8443/piulink/"), None);
    }

    #[test]
    fn direct_bypass_cache_skips_doh_for_ipv4_and_ipv6_literals() {
        let mut v4 = DirectBypassCache {
            phys_iface: Some("en0".into()),
            host: "47.93.41.226".into(),
            port: 8443,
            resolved_ip: None,
            resolved_at: None,
            consecutive_failures: 0,
        };
        assert_eq!(v4.resolve_override(), Some(("en0".into(), None)));

        let mut v6 = DirectBypassCache {
            phys_iface: Some("en0".into()),
            host: "2001:db8::1".into(),
            port: 8443,
            resolved_ip: None,
            resolved_at: None,
            consecutive_failures: 0,
        };
        assert_eq!(v6.resolve_override(), Some(("en0".into(), None)));
    }

    #[test]
    fn summarizes_multiline_curl_ssl_stderr_to_single_line() {
        let stderr = "curl: (60) SSL: no alternative certificate subject name matches target hostname 'atipiu.org'\nMore details here: https://curl.se/docs/sslcerts.html\n\ncurl failed to verify the legitimacy of the server";
        assert_eq!(
            summarize_curl_stderr(stderr),
            "curl: (60) SSL: no alternative certificate subject name matches target hostname 'atipiu.org'"
        );
    }

    #[test]
    fn summarize_curl_stderr_truncates_multibyte_utf8_safely_at_all_boundaries() {
        for pad in 0..8 {
            let prefix = format!("curl: (6) Could not resolve host: {}", "a".repeat(pad));
            let long_cn = format!("{prefix}{}", "内网测试打洞节点".repeat(16));
            assert!(long_cn.len() > 240);
            let summary = summarize_curl_stderr(&long_cn);
            assert!(summary.len() <= 240, "summary exceeded 240 bytes for pad={pad}");
            assert!(summary.ends_with("..."));

            let long_emoji = format!("{prefix}{}", "🌐".repeat(80));
            let emoji_summary = summarize_curl_stderr(&long_emoji);
            assert!(emoji_summary.len() <= 240);
            assert!(emoji_summary.ends_with("..."));
        }
    }

    #[test]
    fn failure_backoff_caps_at_sixty_seconds() {
        assert_eq!(failure_backoff_duration(1), Duration::from_secs(5));
        assert_eq!(failure_backoff_duration(2), Duration::from_secs(10));
        assert_eq!(failure_backoff_duration(3), Duration::from_secs(20));
        assert_eq!(failure_backoff_duration(4), Duration::from_secs(40));
        assert_eq!(failure_backoff_duration(5), Duration::from_secs(60));
        assert_eq!(failure_backoff_duration(9), Duration::from_secs(60));
    }

    #[test]
    fn parse_ifconfig_filters_loopback_link_local_and_fake_ip() {
        let sample = "\
lo0: flags=8049<UP,LOOPBACK,RUNNING,MULTICAST> mtu 16384
\tinet 127.0.0.1 netmask 0xff000000
\tinet6 ::1 prefixlen 128
en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tinet6 fe80::1%en0 prefixlen 64 scopeid 0x4
\tinet 192.168.1.50 netmask 0xffffff00 broadcast 192.168.1.255
\tinet 169.254.10.2 netmask 0xffff0000
\tinet6 2001:db8::42 prefixlen 64 autoconf
utun3: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1500
\tinet 198.18.0.1 --> 198.18.0.2 netmask 0xffff0000
";
        assert_eq!(
            parse_ifconfig_candidate_ips(sample),
            vec!["192.168.1.50".to_string(), "2001:db8::42".to_string()]
        );

        let virtual_and_ordering = "\
bridge100: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tinet 192.168.64.1 netmask 0xffffff00 broadcast 192.168.64.255
vmnet8: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tinet 192.168.150.1 netmask 0xffffff00 broadcast 192.168.150.255
utun4: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1380
\tinet 10.8.0.2 --> 10.8.0.1 netmask 0xffffffff
awdl0: flags=8943<UP,BROADCAST,RUNNING,PROMISC,SIMPLEX,MULTICAST> mtu 1484
\tinet6 fd00::99 prefixlen 64
pdp_ip0: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1500
\tinet 10.120.34.56 --> 10.120.34.1 netmask 0xffffffff
en1: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tinet 192.168.1.77 netmask 0xffffff00 broadcast 192.168.1.255
\tstatus: active
en2: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tinet 192.168.1.99 netmask 0xffffff00 broadcast 192.168.1.255
\tstatus: inactive
";
        assert_eq!(
            parse_ifconfig_candidate_ips(virtual_and_ordering),
            vec!["192.168.1.77".to_string(), "10.120.34.56".to_string()]
        );
    }

    #[test]
    fn rejects_deprecated_addresses_without_discarding_the_device() {
        let ips = parse_ifconfig_candidate_ips(
            "en1: flags=8863<UP,RUNNING>\n\tinet6 2001:db8:a::1 prefixlen 64 deprecated\n\tinet 192.168.0.20 netmask 0xffffff00\n",
        );
        assert_eq!(ips, vec!["192.168.0.20"]);
    }

    #[cfg(unix)]
    #[test]
    fn withdrawn_poll_reaps_child_promptly() {
        let child = Command::new("/bin/sleep").arg("5")
            .stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let started = Instant::now();
        assert!(wait_for_poll(child, &AtomicBool::new(true)).is_none());
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn escape_curl_config_value_rejects_newlines_and_escapes_quotes() {
        assert_eq!(
            escape_curl_config_value(r#"tok"en\1"#),
            Some(r#"tok\"en\\1"#.to_string())
        );
        assert_eq!(escape_curl_config_value("bad\ntoken"), None);
        assert_eq!(escape_curl_config_value("bad\rtoken"), None);
    }

    fn b64_encode(data: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
        for chunk in data.chunks(3) {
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

    fn openssl(args: &[&str], stdin: Option<&[u8]>) -> Option<Vec<u8>> {
        let mut cmd = Command::new("/usr/bin/openssl");
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = cmd.spawn().ok()?;
        match stdin {
            Some(data) => child.stdin.take()?.write_all(data).ok()?,
            None => {
                drop(child.stdin.take());
            }
        }
        let out = child.wait_with_output().ok()?;
        out.status.success().then_some(out.stdout)
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "piulink-p2p-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn verifies_android_style_rsa_offer_signature() {
        let dir = temp_dir("offer");
        let key = dir.join("client.key");
        let cert_pem = dir.join("client.pem");
        let cert_der = dir.join("client.der");
        let key_s = key.to_str().unwrap();
        let pem_s = cert_pem.to_str().unwrap();
        let der_s = cert_der.to_str().unwrap();
        assert!(openssl(
            &[
                "req", "-x509", "-newkey", "rsa:2048", "-keyout", key_s, "-out", pem_s,
                "-days", "2", "-nodes", "-subj", "/CN=android-test",
            ],
            None,
        )
        .is_some());
        assert!(openssl(&["x509", "-in", pem_s, "-outform", "DER", "-out", der_s], None)
            .is_some());
        let cert_bytes = fs::read(&cert_der).unwrap();

        let room = "a".repeat(64);
        let id = "a257c67e524846599b6518b3c3dab48a";
        let time = 1_797_786_498i64;
        let wrapped = b64_encode(&[0x5a; 256]);
        let payload = format!("piulink-punch-v2\n{room}\n{id}\n{time}\n{wrapped}");
        let signature = openssl(
            &["dgst", "-sha256", "-sign", key_s, "-binary"],
            Some(payload.as_bytes()),
        )
        .unwrap();
        let cert_b64 = b64_encode(&cert_bytes);
        let sig_b64 = b64_encode(&signature);

        let offer = PunchOffer {
            id: id.to_owned(),
            time,
            wrapped: wrapped.clone(),
            cert: cert_b64.clone(),
            signature: sig_b64.clone(),
        };
        assert!(verify_offer_signature(&offer, &room));
        assert!(!verify_offer_signature(&offer, &"b".repeat(64)));
        let tampered = PunchOffer {
            id: id.to_owned(),
            time: time + 1,
            wrapped: wrapped.clone(),
            cert: cert_b64.clone(),
            signature: sig_b64.clone(),
        };
        assert!(!verify_offer_signature(&tampered, &room));
        let bad_sig = PunchOffer {
            id: id.to_owned(),
            time,
            wrapped,
            cert: cert_b64,
            signature: b64_encode(&[0u8; 256]),
        };
        assert!(!verify_offer_signature(&bad_sig, &room));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn decrypts_android_oaep_wrapped_offer_secret() {
        let dir = temp_dir("secret");
        let host_key = dir.join("host-key.pem");
        let host_pub = dir.join("host-pub.pem");
        let host_key_s = host_key.to_str().unwrap();
        let host_pub_s = host_pub.to_str().unwrap();
        assert!(openssl(
            &[
                "genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048",
                "-out", host_key_s,
            ],
            None,
        )
        .is_some());
        assert!(openssl(&["pkey", "-in", host_key_s, "-pubout", "-out", host_pub_s], None)
            .is_some());
        let secret = [0x42u8; 32];
        let wrapped = openssl(
            &[
                "pkeyutl",
                "-encrypt",
                "-pubin",
                "-inkey",
                host_pub_s,
                "-pkeyopt",
                "rsa_padding_mode:oaep",
                "-pkeyopt",
                "rsa_oaep_md:sha256",
                "-pkeyopt",
                "rsa_mgf1_md:sha256",
            ],
            Some(&secret),
        )
        .expect("wrap secret");
        assert_eq!(
            decrypt_offer_secret(&dir, &b64_encode(&wrapped)),
            Some(secret.to_vec())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invite_room_matches_link_digest() {
        let owner = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let host_id = "d5aed0bf-2153-4431-bd7a-a2dbf7ad4fb7";
        assert_eq!(
            compute_invite_room(owner, host_id).as_deref(),
            Some("04e76a5fcf9e96f80c3a3c36e21a719f3fc4371bee4e3b7c969532ec7aa9f683")
        );
    }

    #[test]
    fn format_lan_hints_brackets_ipv6_and_avoids_mid_ip_truncation() {
        let hints = format_lan_hints(&[
            "192.168.1.50".to_string(),
            "2001:db8::42".to_string(),
            "[2001:db8::99]".to_string(),
        ]);
        assert_eq!(hints, "192.168.1.50~[2001:db8::42]~[2001:db8::99]");
    }
}
