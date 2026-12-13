use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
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
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl P2pRendezvousRunner {
    pub fn start(
        service_base: String,
        host_id: String,
        owner: String,
        profile_dir: PathBuf,
        direct_bin: Option<PathBuf>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            run_loop(
                stop_bg,
                service_base,
                host_id,
                owner,
                profile_dir,
                direct_bin,
            );
        });
        Self {
            stop,
            handle: Some(handle),
        }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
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

fn curl_post_json(
    url: &str,
    owner: &str,
    body: &Value,
    extra_headers: &[(&str, &str)],
    timeout_secs: u64,
) -> Option<(u16, String)> {
    let payload = serde_json::to_string(body).ok()?;
    let mut cmd = Command::new("/usr/bin/curl");
    cmd.arg("-sS")
        .arg("--max-time")
        .arg(timeout_secs.to_string())
        .arg("-X")
        .arg("POST")
        .arg("-H")
        .arg(format!("Authorization: Bearer {owner}"))
        .arg("-H")
        .arg("Content-Type: application/json")
        .arg("-w")
        .arg("\n__STATUS:%{http_code}");
    for (k, v) in extra_headers {
        cmd.arg("-H").arg(format!("{k}: {v}"));
    }
    cmd.arg("-d").arg(payload).arg(url);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (body_part, status_part) = text.rsplit_once("\n__STATUS:")?;
    let code = status_part.trim().parse::<u16>().ok()?;
    Some((code, body_part.to_owned()))
}

fn b64_decode_bytes(b64: &str) -> Option<Vec<u8>> {
    let out = Command::new("/usr/bin/base64")
        .arg("-d")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()
        .and_then(|mut child| {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(b64.as_bytes());
            }
            child.wait_with_output().ok()
        })?;
    if out.status.success() {
        Some(out.stdout)
    } else {
        None
    }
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
    let mut last_publish = Instant::now() - Duration::from_secs(60);
    let mut active_children: Vec<Child> = Vec::new();
    let mut seen_offers: Vec<String> = Vec::new();

    while !stop.load(Ordering::Relaxed) {
        active_children.retain_mut(|child| matches!(child.try_wait(), Ok(None)));

        if last_publish.elapsed() >= Duration::from_secs(30) {
            let body = json!({ "hostId": host_id, "addresses": [] });
            if let Some((code, _)) = curl_post_json(&publish_url, &owner, &body, &[], 5) {
                if (200..300).contains(&code) {
                    last_publish = Instant::now();
                }
            }
        }

        let Some(cert_b64) = read_host_cert_base64(&profile_dir) else {
            thread::sleep(Duration::from_secs(2));
            continue;
        };
        let poll_body = json!({ "hostId": host_id, "cert": cert_b64 });
        let headers = [
            ("Prefer", "wait=2"),
            ("X-PiuLink-Public-Direct", "enabled"),
        ];
        if let Some((200, text)) = curl_post_json(&poll_url, &owner, &poll_body, &headers, 6) {
            if let Ok(job) = serde_json::from_str::<DirectoryJob>(&text) {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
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
                    if let (Some(bin), Some(secret)) =
                        (direct_bin.as_ref(), decrypt_offer_secret(&profile_dir, &job.offer.wrapped))
                    {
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
                        if let Ok(mut child) = Command::new(bin)
                            .stdin(Stdio::piped())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .spawn()
                        {
                            if let Some(mut stdin) = child.stdin.take() {
                                let _ = writeln!(stdin, "{cfg}");
                            }
                            active_children.push(child);
                        }
                    }
                }
            }
        } else {
            thread::sleep(Duration::from_secs(1));
        }
    }

    for mut child in active_children {
        let _ = child.kill();
        let _ = child.wait();
    }
}
