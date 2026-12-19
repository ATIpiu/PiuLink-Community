use std::fs;
use std::io::Write;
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
    #[allow(dead_code)]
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
            let handle = thread::spawn(move || {
                run_loop(
                    stop_bg,
                    service_base,
                    host_id_bg,
                    owner_bg,
                    profile_dir_bg,
                    direct_bin_bg,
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
        // Never block the macOS UI thread waiting for an in-flight curl request;
        // detach the background threads so they exit promptly when their current calls finish.
        self.handles.clear();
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
        let (host, port) = parse_https_host_port(url).unwrap_or(("atipiu.org".into(), 8443));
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
            if !name.is_empty() && !name.starts_with("utun") && !name.starts_with("tun") {
                return Some(name.to_string());
            }
        }
    }
    None
}

fn resolve_ipv4_via_doh(iface: &str, host: &str) -> Option<String> {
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

fn summarize_curl_stderr(stderr: &str) -> String {
    let preferred = stderr
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("curl:"))
        .or_else(|| stderr.lines().map(str::trim).find(|line| !line.is_empty()));
    let mut out = preferred.unwrap_or("unknown curl error").to_owned();
    if out.len() > 240 {
        out.truncate(237);
        out.push_str("...");
    }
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

fn curl_post_json_once(
    url: &str,
    owner: &str,
    payload: &str,
    extra_headers: &[(&str, &str)],
    timeout_secs: u64,
    bypass: Option<(&str, Option<&str>)>,
) -> Option<(u16, String, Option<i64>)> {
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
        .arg("-H")
        .arg(format!("Authorization: Bearer {owner}"))
        .arg("-H")
        .arg("Content-Type: application/json")
        .arg("-w")
        .arg("\n__STATUS:%{http_code}\n__DATE:%header{date}");
    for (k, v) in extra_headers {
        cmd.arg("-H").arg(format!("{k}: {v}"));
    }
    cmd.arg("-d").arg(payload).arg(url);
    let out = cmd.output().ok()?;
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
        ) {
            bypass_cache.note_success();
            return Some(res);
        }
        bypass_cache.note_failure();
    }
    curl_post_json_once(url, owner, &payload, extra_headers, timeout_secs, None)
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
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    let dir = PathBuf::from(home).join("Library/Logs/PiuLink");
    let _ = fs::create_dir_all(&dir);
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(dir.join("host.log")) {
        let _ = writeln!(f, "[p2p] {msg}");
    }
}

fn run_loop(
    stop: Arc<AtomicBool>,
    service_base: String,
    host_id: String,
    owner: String,
    profile_dir: PathBuf,
    direct_bin: Option<PathBuf>,
) {
    let base = if service_base.ends_with('/') {
        service_base
    } else {
        format!("{service_base}/")
    };
    let publish_url = format!("{base}v1/publish");
    let poll_url = format!("{base}v2/host");
    let mut bypass_cache = DirectBypassCache::from_base_url(&base);
    let mut last_publish = Instant::now() - Duration::from_secs(60);
    let mut consecutive_failures: u32 = 0;
    let mut active_children: Vec<(Child, Option<ChildStdin>)> = Vec::new();
    let mut seen_offers: Vec<String> = Vec::new();
    p2p_log(&format!(
        "runner started server={base} host_id={host_id} direct_bin={}",
        direct_bin.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "NONE".into())
    ));

    while !stop.load(Ordering::Relaxed) {
        active_children.retain_mut(|(child, _)| matches!(child.try_wait(), Ok(None)));

        if last_publish.elapsed() >= Duration::from_secs(60) {
            let body = json!({ "hostId": host_id, "addresses": [] });
            match curl_post_json(&publish_url, &owner, &body, &[], 12, &mut bypass_cache) {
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
        let poll_reply = curl_post_json(&poll_url, &owner, &poll_body, &headers, 35, &mut bypass_cache);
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
                    && !job.offer.cert.is_empty()
                    && job.offer.time >= now - 65
                    && job.offer.time <= now + 45
                    && !seen_offers.contains(&job.offer.id)
                    && active_children.len() < 4
                {
                    if seen_offers.len() >= 128 {
                        seen_offers.remove(0);
                    }
                    seen_offers.push(job.offer.id.clone());
                    p2p_log(&format!("received punch offer id={} server={base}", job.offer.id));
                    match (direct_bin.as_ref(), decrypt_offer_secret(&profile_dir, &job.offer.wrapped)) {
                        (Some(bin), Some(secret)) => {
                            if stop.load(Ordering::Relaxed) {
                                break;
                            }
                            let cfg = json!({
                                "role": "host",
                                "clientId": "host",
                                "privateCompanion": true,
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
                                                p2p_log(&format!("direct[out]: {line}"));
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
                                    active_children.push((child, stdin_keep));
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

    for (mut child, stdin_keep) in active_children {
        drop(stdin_keep);
        let _ = child.kill();
        let _ = child.wait();
    }
    p2p_log(&format!("runner stopped server={base}"));
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn failure_backoff_caps_at_sixty_seconds() {
        assert_eq!(failure_backoff_duration(1), Duration::from_secs(5));
        assert_eq!(failure_backoff_duration(2), Duration::from_secs(10));
        assert_eq!(failure_backoff_duration(3), Duration::from_secs(20));
        assert_eq!(failure_backoff_duration(4), Duration::from_secs(40));
        assert_eq!(failure_backoff_duration(5), Duration::from_secs(60));
        assert_eq!(failure_backoff_duration(9), Duration::from_secs(60));
    }
}
