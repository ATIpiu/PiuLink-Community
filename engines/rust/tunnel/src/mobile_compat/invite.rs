use super::load_pem_identity;
use crate::{service_base, Config, InputConfig, Lease, Role, TunnelSession};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine as _,
};
use rand::{rngs::OsRng, RngCore};
use rsa::{
    pkcs1::DecodeRsaPrivateKey,
    pkcs8::{DecodePrivateKey, DecodePublicKey},
    traits::PublicKeyParts,
    Oaep, Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
use x509_parser::parse_x509_certificate;
use zeroize::Zeroizing;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessInvite {
    pub host_id: String,
    pub host_key: String,
    pub secret: String,
    pub hints: String,
    #[serde(default)]
    pub lan_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessGrant {
    pub status: String,
    pub method: String,
    #[serde(with = "b64_bytes")]
    pub certificate: Vec<u8>,
    pub permit: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedRemoteCode {
    pub service_base: String,
    pub room: String,
    pub host_id: String,
    pub host_key: String,
    pub addresses: Vec<String>,
    pub lan_hints: String,
    pub invite_url: String,
}

pub fn normalize_remote_code(raw: &str) -> Option<String> {
    let digits: String = raw
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '-')
        .collect();
    if digits.len() != 9 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let first = digits.as_bytes()[0];
    if !(b'1'..=b'9').contains(&first) {
        return None;
    }
    Some(digits)
}

pub fn format_remote_code(code: &str) -> String {
    match normalize_remote_code(code) {
        Some(c) => format!("{} {} {}", &c[0..3], &c[3..6], &c[6..9]),
        None => code.trim().to_string(),
    }
}

pub fn derive_remote_code(host_id: &str) -> String {
    let digest = Sha256::digest(
        format!(
            "piulink-remote-code-v1\n{}",
            host_id.trim().to_ascii_lowercase()
        )
        .as_bytes(),
    );
    let mut buf = [0u8; 8];
    buf.copy_from_slice(&digest[..8]);
    let val = u64::from_be_bytes(buf);
    format!("{:09}", 100_000_000u64 + (val % 900_000_000u64))
}

pub fn build_invite_url_from_resolved_code(
    service_base_url: &str,
    room: &str,
    host_id: &str,
    host_key: &str,
    lan_hints: &str,
) -> Result<String, String> {
    let base = service_base(service_base_url, false)?;
    build_invite_url_with_base(&base, room, host_id, host_key, lan_hints)
}

fn build_invite_url_with_base(
    base: &str,
    room: &str,
    host_id: &str,
    host_key: &str,
    lan_hints: &str,
) -> Result<String, String> {
    let room = room.trim();
    if room.len() != 64
        || !room
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err("invalid room identifier".into());
    }
    let host_uuid =
        Uuid::parse_str(host_id.trim()).map_err(|_| "invalid host identifier".to_string())?;
    let host_id = host_uuid.to_string();
    let host_key_upper = host_key.trim().to_ascii_uppercase();
    if !valid_pin(&host_key_upper) {
        return Err("服务端未返回有效主机公钥指纹，已拒绝不安全降级连接".to_string());
    }
    let placeholder = "0".repeat(64);
    let hints = lan_hints.trim();
    Ok(format!(
        "{base}join#{room}.{host_id}.{host_key_upper}.{placeholder}.{hints}"
    ))
}

fn map_resolve_code_status(code: u16) -> (u8, String) {
    match code {
        400 => (3, "请输入有效的 9 位数字远控码".to_string()),
        404 => (2, "未找到该远控码或目标主机当前离线".to_string()),
        429 => (2, "查询过于频繁，请稍后重试".to_string()),
        code => (1, format!("远控码查询服务返回异常（HTTP {code}）")),
    }
}

fn map_resolve_code_error(err: ureq::Error) -> (u8, String) {
    match err {
        ureq::Error::StatusCode(code) => map_resolve_code_status(code),
        other => (0, format!("无法连接远控码查询服务（{other}）")),
    }
}

fn build_lan_hints_from_addresses(addresses: &[String]) -> String {
    let mut hints = String::new();
    let mut count = 0usize;
    for addr in addresses {
        let trimmed = addr.trim();
        if trimmed.is_empty() || parse_local_hint(trimmed).is_none() {
            continue;
        }
        let extra = if hints.is_empty() {
            trimmed.len()
        } else {
            trimmed.len() + 1
        };
        if hints.len() + extra > 192 {
            break;
        }
        if !hints.is_empty() {
            hints.push('~');
        }
        hints.push_str(trimmed);
        count += 1;
        if count >= 4 {
            break;
        }
    }
    hints
}

fn sanitize_lan_hints(raw_hints: &str) -> String {
    let mut hints = String::new();
    let mut count = 0usize;
    let mut seen: Vec<&str> = Vec::new();
    for item in raw_hints.split('~') {
        let trimmed = item.trim();
        if trimmed.is_empty() || seen.contains(&trimmed) || parse_local_hint(trimmed).is_none() {
            continue;
        }
        let extra = if hints.is_empty() {
            trimmed.len()
        } else {
            trimmed.len() + 1
        };
        if hints.len() + extra > 192 {
            break;
        }
        if !hints.is_empty() {
            hints.push('~');
        }
        hints.push_str(trimmed);
        seen.push(trimmed);
        count += 1;
        if count >= 4 {
            break;
        }
    }
    hints
}

fn resolve_remote_code_single(
    client: &ureq::Agent,
    base: &str,
    payload: &[u8],
) -> Result<ResolvedRemoteCode, (u8, String)> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ResolveCodeReply {
        room: String,
        host_id: String,
        #[serde(default)]
        host_key: String,
        #[serde(default)]
        addresses: Vec<String>,
        #[serde(default)]
        lan_hints: String,
    }

    let url = format!("{base}v1/resolve-code");
    match client
        .post(&url)
        .content_type("application/json")
        .send(payload)
    {
        Ok(resp) if resp.status().as_u16() == 200 => {
            let reply: ResolveCodeReply = resp
                .into_body()
                .into_with_config()
                .limit(16 * 1024)
                .read_json()
                .map_err(|e| (1, format!("远控码查询响应无效（{e}）")))?;
            let sanitized = sanitize_lan_hints(&reply.lan_hints);
            let lan_hints = if sanitized.is_empty() {
                build_lan_hints_from_addresses(&reply.addresses)
            } else {
                sanitized
            };
            let host_key_upper = reply.host_key.trim().to_ascii_uppercase();
            let invite_url = build_invite_url_with_base(
                base,
                &reply.room,
                &reply.host_id,
                &host_key_upper,
                &lan_hints,
            )
            .map_err(|e| (1, format!("远控码查询响应无效（{e}）")))?;
            let host_id = Uuid::parse_str(reply.host_id.trim())
                .map(|u| u.to_string())
                .unwrap_or_else(|_| reply.host_id.trim().to_owned());
            Ok(ResolvedRemoteCode {
                service_base: base.to_owned(),
                room: reply.room.trim().to_owned(),
                host_id,
                host_key: host_key_upper,
                addresses: reply.addresses,
                lan_hints,
                invite_url,
            })
        }
        Ok(resp) => Err(map_resolve_code_status(resp.status().as_u16())),
        Err(err) => Err(map_resolve_code_error(err)),
    }
}

fn resolve_remote_code_on_bases(
    bases: &[String],
    code: &str,
) -> Result<ResolvedRemoteCode, String> {
    if bases.is_empty() {
        return Err("无法连接远控码查询服务".to_string());
    }

    let client: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into();

    let payload = serde_json::to_vec(&serde_json::json!({ "code": code }))
        .map_err(|e| e.to_string())?;

    if bases.len() == 1 {
        return resolve_remote_code_single(&client, &bases[0], &payload)
            .map_err(|(_, msg)| msg);
    }

    let payload = Arc::new(payload);
    let (tx, rx) = mpsc::channel();
    for base in bases {
        let client_c = client.clone();
        let base_c = base.clone();
        let payload_c = payload.clone();
        let tx_c = tx.clone();
        std::thread::spawn(move || {
            let res = resolve_remote_code_single(&client_c, &base_c, payload_c.as_slice());
            let _ = tx_c.send(res);
        });
    }
    drop(tx);

    let mut best_err: Option<(u8, String)> = None;
    for _ in 0..bases.len() {
        let Ok(res) = rx.recv() else {
            break;
        };
        match res {
            Ok(resolved) => return Ok(resolved),
            Err(err) => record_invite_error(&mut best_err, err),
        }
    }

    Err(best_err
        .map(|(_, msg)| msg)
        .unwrap_or_else(|| "无法连接远控码查询服务".to_string()))
}

pub fn resolve_remote_code(
    servers: &[String],
    raw_code: &str,
) -> Result<ResolvedRemoteCode, String> {
    let code = normalize_remote_code(raw_code)
        .ok_or_else(|| "请输入有效的 9 位数字远控码".to_string())?;

    let mut bases: Vec<String> = Vec::new();
    for raw in servers {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(base) = service_base(trimmed, false) {
            if !bases
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&base))
            {
                bases.push(base);
            }
        }
    }
    if bases.is_empty() {
        if servers.iter().all(|s| s.trim().is_empty()) {
            bases.push("https://47.93.41.226:8443/piulink/".to_owned());
            bases.push("https://atipiu.org:8443/piulink/".to_owned());
        } else {
            return Err("未配置有效的远控服务器地址".to_string());
        }
    }

    resolve_remote_code_on_bases(&bases, &code)
}

mod b64_bytes {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Vec<u8>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let txt = String::deserialize(d)?;
        if txt.is_empty() {
            return Ok(Vec::new());
        }
        STANDARD.decode(txt).map_err(serde::de::Error::custom)
    }
}

pub fn hex_upper(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02X}");
    }
    s
}

pub(super) fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

pub fn valid_pin(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(&b))
}

pub(super) fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

pub fn certificate_pin(der: &[u8]) -> Result<String, String> {
    let (_, cert) = parse_x509_certificate(der)
        .map_err(|_| "invalid saved Host certificate".to_string())?;
    Ok(hex_upper(&Sha256::digest(cert.public_key().raw)))
}

pub(super) fn parse_local_hint(hint: &str) -> Option<bool> {
    if hint.contains('%') {
        return None;
    }
    let (ip, explicit_port) = match hint.parse::<IpAddr>() {
        Ok(ip) => (ip, false),
        Err(_) => {
            let address: SocketAddr = hint.parse().ok()?;
            if !(1024..=65514).contains(&address.port()) {
                return None;
            }
            (address.ip(), true)
        }
    };
    let local = match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private() || (o[0] == 100 && (64..=127).contains(&o[1]))
        }
        IpAddr::V6(v6) => v6.to_ipv4_mapped().is_none() && v6.is_unique_local(),
    };
    local.then_some(explicit_port)
}

fn split_access_invite(link: &str) -> Result<(&str, &str), String> {
    let invalid = || "invalid Host invitation".to_owned();
    let (page, fragment) = link.split_once('#').ok_or_else(invalid)?;
    // Sharing apps append tracking parameters to the page, before the secret.
    // Do not pass those parameters along to the rendezvous service.
    let page = page.split_once('?').map_or(page, |(path, _)| path);
    let prefix = page.strip_suffix('/').unwrap_or(page)
        .strip_suffix("join").filter(|p| p.ends_with('/')).ok_or_else(invalid)?;
    service_base(prefix, false).map_err(|_| invalid())?;
    Ok((prefix, fragment))
}

pub fn parse_access_invite(link: &str) -> Result<AccessInvite, String> {
    let (_, fragment) = split_access_invite(link)?;
    let parts: Vec<&str> = fragment.splitn(5, '.').collect();
    if parts.len() != 2 && parts.len() != 5 {
        return Err("invalid invitation format".into());
    }
    let room = parts[0];
    if room.len() != 64 || !room.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err("invalid invitation format".into());
    }
    let host_uuid = Uuid::parse_str(parts[1]).map_err(|_| "invalid invitation format".to_string())?;
    if parts.len() == 2 {
        return Ok(AccessInvite {
            host_id: host_uuid.to_string(),
            host_key: String::new(),
            secret: String::new(),
            hints: String::new(),
            lan_only: false,
        });
    }
    if !valid_pin(parts[2]) || !valid_pin(parts[3]) || parts[4].len() > 192 {
        return Err("invalid device invitation".into());
    }
    let is_remote_code_invite = parts[3].bytes().all(|b| b == b'0');
    let mut lan_only = false;
    let mut valid_hints: Vec<&str> = Vec::new();
    if !parts[4].is_empty() {
        for (index, hint) in parts[4].split('~').enumerate() {
            if !is_remote_code_invite && index >= 4 {
                return Err("invalid device invitation".into());
            }
            if valid_hints.len() >= 4 {
                break;
            }
            let trimmed = hint.trim();
            if trimmed.is_empty() {
                if !is_remote_code_invite {
                    return Err("invalid local address hint".into());
                }
                continue;
            }
            if let Some(explicit_port) = parse_local_hint(trimmed) {
                if !is_remote_code_invite {
                    lan_only |= explicit_port;
                }
                if !valid_hints.contains(&trimmed) {
                    valid_hints.push(trimmed);
                }
            } else if is_remote_code_invite || trimmed.parse::<IpAddr>().is_ok() {
                // Skip non-local bare IP hints (e.g. public IPv6 2000::/3 or public IPv4
                // leaked by older hosts) and invalid remote-code hints instead of rejecting
                // the entire invitation.
                continue;
            } else {
                return Err("invalid local address hint".into());
            }
        }
    }
    Ok(AccessInvite {
        host_id: host_uuid.to_string(),
        host_key: parts[2].to_owned(),
        secret: parts[3].to_owned(),
        hints: valid_hints.join("~"),
        lan_only,
    })
}

fn is_official_rendezvous_base(url: &str) -> bool {
    const OFFICIAL: [&str; 3] = [
        "https://47.93.41.226:8443/piulink/",
        "https://atipiu.org:8443/piulink/",
        "https://piulink.atipiu.org:8443/piulink/",
    ];
    OFFICIAL.iter().any(|o| url.eq_ignore_ascii_case(o))
}

fn candidate_bases(primary: &str) -> Vec<String> {
    let mut bases = vec![primary.to_owned()];
    // Only fall back between built-in official servers when `primary` is itself official.
    // Never forward a custom self-hosted rendezvous server's room bearer token to official hosts.
    if is_official_rendezvous_base(primary) {
        for fallback in [
            "https://47.93.41.226:8443/piulink/",
            "https://atipiu.org:8443/piulink/",
        ] {
            if !bases
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(fallback))
            {
                bases.push(fallback.to_owned());
            }
        }
    }
    bases
}

fn map_invite_status(code: u16) -> (u8, String) {
    match code {
        401 => (
            3,
            "邀请凭据被拒绝（HTTP 401）。请在被控电脑重新复制邀请链接".to_string(),
        ),
        403 => (
            3,
            "主机的公网入口未开启（HTTP 403）。请在被控电脑开启「允许公网直连」，也可以连接到同一局域网后重试".to_string(),
        ),
        404 => (
            2,
            "邀请已关闭、已过期或主机离线（HTTP 404）。请在被控电脑检查邀请状态".to_string(),
        ),
        429 => (
            2,
            "主机正在建立其他直连（HTTP 429），请稍后重试".to_string(),
        ),
        code => (1, format!("invitation service returned HTTP {code}")),
    }
}

fn map_invite_error(err: ureq::Error) -> (u8, String) {
    match err {
        ureq::Error::StatusCode(code) => map_invite_status(code),
        other => (
            0,
            format!("could not contact the invitation service ({other})"),
        ),
    }
}

fn record_invite_error(best: &mut Option<(u8, String)>, next: (u8, String)) {
    if best.as_ref().is_none_or(|(prio, _)| next.0 > *prio) {
        *best = Some(next);
    }
}

pub fn loopback_ipv4_for_host_id(host_id: &str) -> Ipv4Addr {
    let digest = Sha256::digest(host_id.as_bytes());
    let b1 = 1 + (digest[0] % 250);
    let b2 = digest[1];
    let b3 = 1 + (digest[2] % 253);
    Ipv4Addr::new(127, b1, b2, b3)
}

pub fn loopback_host_for_id(host_id: &str) -> String {
    #[cfg(any(target_os = "ios", target_os = "macos"))]
    {
        let _ = host_id;
        "127.0.0.1".to_owned()
    }
    #[cfg(not(any(target_os = "ios", target_os = "macos")))]
    {
        if host_id.trim().is_empty() {
            "127.0.0.1".to_owned()
        } else {
            loopback_ipv4_for_host_id(host_id).to_string()
        }
    }
}

fn parse_retry_after_duration(header: Option<&str>) -> Duration {
    const MIN_BACKOFF: Duration = Duration::from_millis(200);
    const MAX_BACKOFF: Duration = Duration::from_millis(3000);
    const DEFAULT_BACKOFF: Duration = Duration::from_millis(500);
    let Some(raw) = header.map(str::trim).filter(|s| !s.is_empty()) else {
        return DEFAULT_BACKOFF;
    };
    if let Ok(secs) = raw.parse::<u64>() {
        return Duration::from_secs(secs).clamp(MIN_BACKOFF, MAX_BACKOFF);
    }
    if let Some(target_unix) = parse_http_date_unix(raw) {
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let delta = target_unix.saturating_sub(now_unix).max(0) as u64;
        return Duration::from_secs(delta).clamp(MIN_BACKOFF, MAX_BACKOFF);
    }
    DEFAULT_BACKOFF
}

fn post_identity_with_retry(
    client: &ureq::Agent,
    candidate: &str,
    auth_hdr: &str,
    done: &AtomicBool,
) -> Result<ureq::http::Response<ureq::Body>, (u8, String)> {
    const MAX_429_RETRIES: usize = 2;
    let url = format!("{candidate}v2/identity");
    for attempt in 0..=MAX_429_RETRIES {
        if done.load(Ordering::Acquire) {
            return Err((0, "cancelled".into()));
        }
        match client
            .post(&url)
            .header("Authorization", auth_hdr)
            .send_empty()
        {
            Ok(resp) if resp.status().is_success() => return Ok(resp),
            Ok(resp) => {
                let code = resp.status().as_u16();
                if code == 429 && attempt < MAX_429_RETRIES && !done.load(Ordering::Acquire) {
                    let delay = parse_retry_after_duration(
                        resp.headers()
                            .get("Retry-After")
                            .and_then(|v| v.to_str().ok()),
                    );
                    std::thread::sleep(delay);
                    continue;
                }
                return Err(map_invite_status(code));
            }
            Err(err) => return Err(map_invite_error(err)),
        }
    }
    Err(map_invite_status(429))
}

fn race_identity_requests(
    client: &ureq::Agent,
    candidates: &[String],
    auth_hdr: &str,
) -> Result<(String, ureq::http::Response<ureq::Body>), String> {
    if candidates.len() <= 1 {
        let candidate = candidates
            .first()
            .ok_or_else(|| "could not contact the invitation service".to_string())?;
        let done = AtomicBool::new(false);
        return post_identity_with_retry(client, candidate, auth_hdr, &done)
            .map(|resp| (candidate.clone(), resp))
            .map_err(|(_, msg)| msg);
    }
    let done = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    for candidate in candidates {
        let client_c = client.clone();
        let cand_c = candidate.clone();
        let auth_c = auth_hdr.to_owned();
        let done_c = done.clone();
        let tx_c = tx.clone();
        std::thread::spawn(move || {
            let res = post_identity_with_retry(&client_c, &cand_c, &auth_c, &done_c);
            let _ = tx_c.send((cand_c, res));
        });
    }
    drop(tx);

    let mut best_err: Option<(u8, String)> = None;
    for _ in 0..candidates.len() {
        let Ok((cand, res)) = rx.recv() else {
            break;
        };
        match res {
            Ok(resp) => {
                done.store(true, Ordering::Release);
                return Ok((cand, resp));
            }
            Err(err) => record_invite_error(&mut best_err, err),
        }
    }
    Err(best_err
        .map(|(_, msg)| msg)
        .unwrap_or_else(|| "could not contact the invitation service".to_string()))
}

pub fn start_invite(
    link: &str,
    cert_pem: &[u8],
    key_pem: &[u8],
    pinned_der: &[u8],
) -> Result<TunnelSession, String> {
    let (prefix, fragment) = split_access_invite(link)?;
    let base = prefix.to_owned();
    let details = parse_access_invite(link).map_err(|_| "invalid PiuLink invitation".to_string())?;
    if details.lan_only {
        return Err("This invitation is for a direct local connection only".into());
    }
    let room = fragment
        .split('.')
        .next()
        .ok_or_else(|| "invalid PiuLink invitation".to_string())?;

    let (client_cert_der, _) = load_pem_identity(cert_pem, key_pem)?;
    let key_str = std::str::from_utf8(key_pem).map_err(|_| "invalid Moonlight identity".to_string())?;
    let signer = RsaPrivateKey::from_pkcs8_pem(key_str)
        .or_else(|_| RsaPrivateKey::from_pkcs1_pem(key_str))
        .map_err(|_| "Moonlight identity must use RSA".to_string())?;

    let client: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into();
    let auth_hdr = format!("Bearer {room}");
    let candidates = candidate_bases(&base);

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PeerIdentity {
        #[serde(with = "b64_bytes")]
        cert: Vec<u8>,
        #[serde(default)]
        public_direct: Option<String>,
    }
    let (identity_base, identity_resp) = race_identity_requests(&client, &candidates, &auth_hdr)?;
    let server_clock = identity_resp
        .headers()
        .get("Date")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_http_date_unix)
        .map(|unix| (unix, Instant::now()));
    let peer: PeerIdentity = identity_resp
        .into_body()
        .into_with_config()
        .limit(8192)
        .read_json()
        .map_err(|e| format!("invalid invitation response: {e}"))?;

    if pinned_der.is_empty() && details.host_key.is_empty() {
        return Err("Host invitation is missing a verified Host certificate pin".into());
    }
    if !pinned_der.is_empty() && pinned_der != peer.cert.as_slice() {
        return Err("Host certificate differs from the saved pairing".into());
    }
    let (rest, parsed_cert) =
        parse_x509_certificate(&peer.cert).map_err(|_| "invalid Host certificate".to_string())?;
    if !rest.is_empty() {
        return Err("invalid Host certificate".into());
    }
    if !details.host_key.is_empty()
        && hex_upper(&Sha256::digest(parsed_cert.public_key().raw)) != details.host_key
    {
        return Err("Host certificate differs from the invitation".into());
    }
    if peer.public_direct.as_deref() == Some("disabled") {
        return Err("主机的公网入口未开启。请在被控电脑开启「允许公网直连」，也可以连接到同一局域网后重试".into());
    }
    let host_pub = RsaPublicKey::from_public_key_der(parsed_cert.public_key().raw)
        .map_err(|_| "invalid Host public key".to_string())?;
    if !(256..=512).contains(&host_pub.size()) {
        return Err("invalid Host public key".into());
    }

    let mut key = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(key.as_mut());

    #[derive(Deserialize)]
    struct OpenReply {
        ticket: String,
    }
    let mut ordered = Vec::with_capacity(candidates.len());
    ordered.push(identity_base.clone());
    for candidate in candidates {
        if candidate != identity_base {
            ordered.push(candidate);
        }
    }
    let mut id_bytes = [0u8; 16];
    OsRng.fill_bytes(&mut id_bytes);
    let request_id = hex_lower(&id_bytes);
    let wrapped = host_pub
        .encrypt(&mut OsRng, Oaep::new::<Sha256>(), key.as_ref())
        .map_err(|_| "encrypt session key failed".to_string())?;
    let wrapped_b64 = STANDARD.encode(&wrapped);
    let mut best_open_err: Option<(u8, String)> = None;
    let mut open_hit = None;
    for candidate in ordered {
        let mut local_clock = server_clock;
        let mut clock_retried = false;
        let mut rate_limit_retries = 0usize;
        loop {
            let now = anchored_unix_secs(local_clock)?;
            let digest = Sha256::digest(
                format!("piulink-punch-v2\n{room}\n{request_id}\n{now}\n{wrapped_b64}").as_bytes(),
            );
            let sig = signer
                .sign(Pkcs1v15Sign::new::<Sha256>(), &digest)
                .map_err(|_| "sign punch request failed".to_string())?;

            let offer = serde_json::to_vec(&serde_json::json!({
                "id": request_id,
                "time": now,
                "wrapped": wrapped_b64,
                "cert": STANDARD.encode(client_cert_der.as_ref()),
                "signature": STANDARD.encode(&sig),
            }))
            .map_err(|e| e.to_string())?;

            match client
                .post(&format!("{candidate}v2/open"))
                .header("Authorization", &auth_hdr)
                .content_type("application/json")
                .send(offer.as_slice())
            {
                Ok(resp) if resp.status().is_success() => {
                    open_hit = Some((candidate.clone(), request_id.clone(), resp));
                    break;
                }
                Ok(resp) => {
                    let code = resp.status().as_u16();
                    let resp_clock = resp
                        .headers()
                        .get("Date")
                        .and_then(|v| v.to_str().ok())
                        .and_then(parse_http_date_unix)
                        .map(|unix| (unix, Instant::now()));
                    if code == 400 && !clock_retried && resp_clock.is_some() {
                        clock_retried = true;
                        local_clock = resp_clock;
                        continue;
                    }
                    if code == 429 && rate_limit_retries < 2 {
                        rate_limit_retries += 1;
                        let delay = parse_retry_after_duration(
                            resp.headers()
                                .get("Retry-After")
                                .and_then(|v| v.to_str().ok()),
                        );
                        std::thread::sleep(delay);
                        continue;
                    }
                    record_invite_error(&mut best_open_err, map_invite_status(code));
                    break;
                }
                Err(err) => {
                    record_invite_error(&mut best_open_err, map_invite_error(err));
                    break;
                }
            }
        }
        if open_hit.is_some() {
            break;
        }
    }
    let (open_base, winning_request_id, open_resp) = open_hit.ok_or_else(|| {
        best_open_err
            .map(|(_, msg)| msg)
            .unwrap_or_else(|| "could not contact the invitation service".to_string())
    })?;
    let reply: OpenReply = open_resp
        .into_body()
        .into_with_config()
        .limit(8192)
        .read_json()
        .map_err(|e| format!("invalid invitation response: {e}"))?;

    let cfg = Config::from_input(
        InputConfig {
            lease: Lease {
                service_base: open_base,
                lease_id: winning_request_id,
                ticket: reply.ticket,
                transport_key: URL_SAFE_NO_PAD.encode(key.as_ref()),
                source_client_id: "source".into(),
                host_client_id: "host".into(),
                expires_at: None,
            },
            client_id: "source".into(),
            role: Role::Source,
            listen_host: loopback_host_for_id(&details.host_id),
            forward_host: "127.0.0.1".into(),
            private_companion: false,
            private_file_transfer_port: 0,
            ephemeral_file_port: false,
            reverse_file_target_port: 0,
            tcp_ports: Vec::new(),
            udp_ports: Vec::new(),
            reverse_file_transfer: false,
            allow_ephemeral_port_fallback: true,
            default_gateway_v4: None,
            transport_mode: crate::env_transport_preference()
                .unwrap_or(crate::TransportPreference::Auto),
            tcp_relay_addr: crate::env_tcp_relay_addr(),
        },
        true,
        0,
    );

    TunnelSession::start(cfg, None).map_err(|err| {
        if !details.host_key.is_empty() && peer.public_direct.as_deref() == Some("enabled") {
            format!("主机报告公网入口已开启，但本次 P2P 打洞未成功（{err}）。请尝试切换网络，并检查当前网络是否允许 UDP。如果愿意给个机会的话，请先升级到最新版本；若问题仍然存在，欢迎加 QQ 群 1132220579 @群主定向微调。")
        } else {
            format!("本次 P2P 打洞未成功（{err}），暂时无法确认主机公网入口状态。请在被控电脑检查「允许公网直连」。如果愿意给个机会的话，请先升级到最新版本；若问题仍然存在，欢迎加 QQ 群 1132220579 @群主定向微调。")
        }
    })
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

/// Parses an RFC 9110 HTTP `Date` header (IMF-fixdate, RFC 850, or ANSI C `asctime()`)
/// into Unix epoch seconds so client offer timestamps stay anchored to the server clock.
fn parse_http_date_unix(value: &str) -> Option<i64> {
    let parts: Vec<&str> = value.trim().split_whitespace().collect();
    let (day, month, year, hms_str) = match parts.as_slice() {
        // IMF-fixdate: Fri, 18 Dec 2026 16:37:42 GMT
        [wkday, d, m, y, hms, tz] if wkday.ends_with(',') && tz.eq_ignore_ascii_case("GMT") => {
            (d.parse::<i64>().ok()?, parse_http_month(m)?, y.parse::<i64>().ok()?, *hms)
        }
        // RFC 850: Friday, 18-Dec-26 16:37:42 GMT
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
        // ANSI C asctime(): Fri Dec 18 16:37:42 2026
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

fn anchored_unix_secs(server_clock: Option<(i64, Instant)>) -> Result<u64, String> {
    if let Some((server_unix, captured_at)) = server_clock {
        if let Ok(ts) = u64::try_from(server_unix.saturating_add(captured_at.elapsed().as_secs() as i64)) {
            return Ok(ts);
        }
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "system clock error".to_string())
        .map(|d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::{
        anchored_unix_secs, candidate_bases, loopback_ipv4_for_host_id, parse_http_date_unix,
        parse_retry_after_duration, race_identity_requests, record_invite_error,
    };
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::{Duration, Instant},
    };

    #[test]
    fn loopback_ipv4_for_host_id_is_deterministic_and_valid() {
        let ip1 = loopback_ipv4_for_host_id("host-alpha");
        let ip2 = loopback_ipv4_for_host_id("host-alpha");
        let ip3 = loopback_ipv4_for_host_id("host-beta");
        assert_eq!(ip1, ip2);
        assert_ne!(ip1, ip3);
        assert!(ip1.is_loopback());
        assert_ne!(ip1, std::net::Ipv4Addr::LOCALHOST);
        assert!(ip3.is_loopback());
    }

    #[test]
    fn parse_retry_after_duration_clamps_and_defaults() {
        assert_eq!(parse_retry_after_duration(None), Duration::from_millis(500));
        assert_eq!(parse_retry_after_duration(Some("0")), Duration::from_millis(200));
        assert_eq!(parse_retry_after_duration(Some("1")), Duration::from_secs(1));
        assert_eq!(parse_retry_after_duration(Some("99")), Duration::from_secs(3));
    }

    #[test]
    fn race_identity_requests_picks_fast_server_and_retries_429() {
        // Server 1 returns 429 once with Retry-After: 0 (clamped to 200ms) then 200 OK.
        let srv1 = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr1 = srv1.local_addr().unwrap();
        let hits1 = Arc::new(AtomicUsize::new(0));
        let hits1_c = hits1.clone();
        let t1 = std::thread::spawn(move || {
            for _ in 0..2 {
                if let Ok((mut s, _)) = srv1.accept() {
                    let mut buf = [0u8; 1024];
                    let _ = s.read(&mut buf);
                    let n = hits1_c.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        let _ = s.write_all(
                            b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        );
                    } else {
                        let body = r#"{"cert":""}"#;
                        let _ = s.write_all(
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                            .as_bytes(),
                        );
                    }
                }
            }
        });

        let client: ureq::Agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(3)))
            .build()
            .into();
        let base1 = format!("http://{addr1}/piulink/");
        let (won, resp) =
            race_identity_requests(&client, &[base1.clone()], "Bearer deadbeef").unwrap();
        assert_eq!(won, base1);
        assert_eq!(resp.status().as_u16(), 200);
        assert_eq!(hits1.load(Ordering::SeqCst), 2);
        let _ = t1.join();
    }

    #[test]
    fn parse_http_date_unix_valid_and_invalid() {
        assert_eq!(
            parse_http_date_unix("Thu, 01 Jan 1970 00:00:00 GMT"),
            Some(0)
        );
        assert_eq!(
            parse_http_date_unix("Fri, 18 Dec 2026 16:37:42 GMT"),
            Some(1_797_611_862)
        );
        assert_eq!(
            parse_http_date_unix("Thu, 29 Feb 2024 12:00:00 GMT"),
            Some(1_709_208_000)
        );
        assert_eq!(
            parse_http_date_unix("Friday, 18-Dec-26 16:37:42 GMT"),
            Some(1_797_611_862)
        );
        assert_eq!(
            parse_http_date_unix("Fri Dec 18 16:37:42 2026"),
            Some(1_797_611_862)
        );
        assert_eq!(parse_http_date_unix("Thu, 29 Feb 2025 12:00:00 GMT"), None);
        assert_eq!(parse_http_date_unix("Fri, 18 Dec 2026 16:37:42 UTC"), None);
        assert_eq!(parse_http_date_unix("invalid"), None);
    }

    #[test]
    fn anchored_unix_secs_prefers_server_clock() {
        let now = anchored_unix_secs(Some((1_797_611_862, Instant::now()))).unwrap();
        assert!((1_797_611_862..=1_797_611_865).contains(&now));
    }

    #[test]
    fn custom_invite_keeps_its_prefix_and_drops_only_page_tracking() {
        let fragment = format!("{}.12345678-1234-1234-1234-123456789abc", "a".repeat(64));
        for mount in ["/", "/piulink/", "/team/piu/", "/x/y/z/"] {
            let base = format!("https://relay.example.org{mount}");
            for page in ["join", "join/", "join?im=1", "join/?im=1"] {
                let link = format!("{base}{page}#{fragment}");
                assert_eq!(super::split_access_invite(&link).unwrap(), (base.as_str(), fragment.as_str()));
                assert!(super::parse_access_invite(&link).is_ok());
                assert_eq!(super::candidate_bases(&base), vec![base.clone()]);
            }
        }
        for bad in [
            "http://relay.example.org/team/join", "https://user@relay.example.org/team/join",
            "https://relay.example.org/a//join", "https://relay.example.org/a/../join",
            "https://relay.example.org/a/%2e%2e/join", "https://relay.example.org/notjoin",
            "https://relay.example.org/team/join//", "https://relay.example.org/team/?foo=join",
        ] {
            assert!(super::parse_access_invite(&format!("{bad}#{fragment}")).is_err(), "{bad}");
        }
    }

    #[test]
    fn candidate_bases_deduplicates_and_preserves_primary_order() {
        let bases = candidate_bases("https://47.93.41.226:8443/piulink/");
        assert_eq!(
            bases,
            vec![
                "https://47.93.41.226:8443/piulink/".to_string(),
                "https://atipiu.org:8443/piulink/".to_string(),
            ]
        );
        let custom = candidate_bases("https://example.org:8443/piulink/");
        assert_eq!(
            custom,
            vec!["https://example.org:8443/piulink/".to_string()]
        );
    }

    #[test]
    fn invite_error_priority_keeps_disabled_and_404_over_tls_error() {
        let mut best = None;
        record_invite_error(&mut best, (2, "offline".into()));
        record_invite_error(&mut best, (0, "tls error".into()));
        assert_eq!(best, Some((2, "offline".into())));
        record_invite_error(&mut best, (3, "disabled".into()));
        assert_eq!(best, Some((3, "disabled".into())));
    }

    #[test]
    fn normalize_and_format_remote_code_behaviour() {
        use super::{format_remote_code, normalize_remote_code};

        assert_eq!(
            normalize_remote_code("123 456 789"),
            Some("123456789".to_string())
        );
        assert_eq!(
            normalize_remote_code(" 987-654-321\t\n"),
            Some("987654321".to_string())
        );
        assert_eq!(
            normalize_remote_code("555000111"),
            Some("555000111".to_string())
        );
        // Leading zero is rejected.
        assert_eq!(normalize_remote_code("012345678"), None);
        // Wrong length or non-digits rejected.
        assert_eq!(normalize_remote_code("12345678"), None);
        assert_eq!(normalize_remote_code("1234567890"), None);
        assert_eq!(normalize_remote_code("12345a789"), None);
        assert_eq!(normalize_remote_code(""), None);

        assert_eq!(format_remote_code("123456789"), "123 456 789");
        assert_eq!(format_remote_code("123-456-789"), "123 456 789");
        assert_eq!(format_remote_code("  bad-code  "), "bad-code");
    }

    #[test]
    fn derive_remote_code_is_deterministic_case_insensitive_and_valid() {
        use super::{derive_remote_code, normalize_remote_code};

        let id_lower = "550e8400-e29b-41d4-a716-446655440000";
        let id_upper = "  550E8400-E29B-41D4-A716-446655440000  ";
        let code1 = derive_remote_code(id_lower);
        let code2 = derive_remote_code(id_upper);
        assert_eq!(code1, code2);
        assert_eq!(code1.len(), 9);
        assert_eq!(normalize_remote_code(&code1), Some(code1.clone()));
        assert!((b'1'..=b'9').contains(&code1.as_bytes()[0]));

        let other = derive_remote_code("550e8400-e29b-41d4-a716-446655440001");
        assert_ne!(code1, other);
    }

    #[test]
    fn build_invite_url_from_resolved_code_roundtrips_through_parse_access_invite() {
        use super::{build_invite_url_from_resolved_code, parse_access_invite};

        let base = "https://atipiu.org:8443/piulink/";
        let room = "a".repeat(64);
        let host_id = "550e8400-e29b-41d4-a716-446655440000";
        let host_key = "B".repeat(64);
        let hints = "192.168.1.42~10.0.0.7";

        // Full pinned invite with LAN hints.
        let url_pinned =
            build_invite_url_from_resolved_code(base, &room, host_id, &host_key, hints).unwrap();
        let parsed = parse_access_invite(&url_pinned).unwrap();
        assert_eq!(parsed.host_id, host_id);
        assert_eq!(parsed.host_key, host_key);
        assert_eq!(parsed.secret, "0".repeat(64));
        assert_eq!(parsed.hints, hints);
        assert!(!parsed.lan_only);

        // Full pinned invite with empty LAN hints.
        let url_no_hints =
            build_invite_url_from_resolved_code(base, &room, host_id, &host_key, "").unwrap();
        let parsed_no_hints = parse_access_invite(&url_no_hints).unwrap();
        assert_eq!(parsed_no_hints.host_id, host_id);
        assert_eq!(parsed_no_hints.host_key, host_key);
        assert_eq!(parsed_no_hints.hints, "");

        // Full pinned invite with custom-port LAN hints stays P2P-capable (lan_only == false).
        let custom_port_hints = "192.168.1.42:45691~10.0.0.7:48989";
        let url_custom_port = build_invite_url_from_resolved_code(
            base,
            &room,
            host_id,
            &host_key,
            custom_port_hints,
        )
        .unwrap();
        let parsed_custom_port = parse_access_invite(&url_custom_port).unwrap();
        assert_eq!(parsed_custom_port.hints, custom_port_hints);
        assert!(!parsed_custom_port.lan_only);

        // Missing or invalid host_key MUST be rejected (no silent unpinned downgrade).
        assert_eq!(
            build_invite_url_from_resolved_code(base, &room, host_id, "", hints).unwrap_err(),
            "服务端未返回有效主机公钥指纹，已拒绝不安全降级连接"
        );
        assert_eq!(
            build_invite_url_from_resolved_code(base, &room, host_id, "not-a-pin", hints)
                .unwrap_err(),
            "服务端未返回有效主机公钥指纹，已拒绝不安全降级连接"
        );

        // Invalid room or host_id rejected.
        assert!(build_invite_url_from_resolved_code(base, "short", host_id, &host_key, "").is_err());
        assert!(build_invite_url_from_resolved_code(base, &room, "not-a-uuid", &host_key, "").is_err());

        // Invalid individual lanHints (public IPv6 2000::/3, public IPv4) are skipped instead of
        // rejecting the entire invite code.
        let mixed_hints = "2408:8207:1234::1~192.168.1.42~114.242.10.20~fd00::5";
        let url_mixed =
            build_invite_url_from_resolved_code(base, &room, host_id, &host_key, mixed_hints)
                .unwrap();
        let parsed_mixed = parse_access_invite(&url_mixed).unwrap();
        assert_eq!(parsed_mixed.hints, "192.168.1.42~fd00::5");
        assert!(!parsed_mixed.lan_only);
    }

    #[test]
    fn resolve_remote_code_on_bases_handles_fallback_and_errors() {
        use super::resolve_remote_code_on_bases;

        let room = "f".repeat(64);
        let host_id = "550e8400-e29b-41d4-a716-446655440000";
        let host_key = "A".repeat(64);

        fn read_http_post(s: &mut std::net::TcpStream) {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut req = Vec::new();
            let mut buf = [0u8; 512];
            let mut header_end = None;
            let mut content_len = 0usize;
            while let Ok(n) = s.read(&mut buf) {
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
                if header_end.is_none() {
                    if let Some(pos) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        let end = pos + 4;
                        header_end = Some(end);
                        let hdr = String::from_utf8_lossy(&req[..pos]);
                        for line in hdr.lines() {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.eq_ignore_ascii_case("content-length") {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                    }
                }
                if let Some(end) = header_end {
                    if req.len() >= end + content_len {
                        break;
                    }
                }
            }
        }

        // Server 1 returns 404, Server 2 returns 200 OK.
        let srv1 = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr1 = srv1.local_addr().unwrap();
        let t1 = std::thread::spawn(move || {
            if let Ok((mut s, _)) = srv1.accept() {
                read_http_post(&mut s);
                let _ = s.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                let _ = s.flush();
            }
        });

        let srv2 = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr2 = srv2.local_addr().unwrap();
        let room_c = room.clone();
        let host_key_c = host_key.clone();
        let t2 = std::thread::spawn(move || {
            if let Ok((mut s, _)) = srv2.accept() {
                read_http_post(&mut s);
                let body = format!(
                    r#"{{"room":"{room_c}","hostId":"{host_id}","hostKey":"{host_key_c}","addresses":["192.168.1.10"],"lanHints":"8.8.8.8~192.168.1.10:48989~127.0.0.1~invalid"}}"#
                );
                let _ = s.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .as_bytes(),
                );
                let _ = s.flush();
            }
        });

        let base1 = format!("http://{addr1}/piulink/");
        let base2 = format!("http://{addr2}/piulink/");
        let resolved = resolve_remote_code_on_bases(&[base1, base2.clone()], "123456789").unwrap();
        assert_eq!(resolved.service_base, base2);
        assert_eq!(resolved.room, room);
        assert_eq!(resolved.host_id, host_id);
        assert_eq!(resolved.host_key, host_key);
        assert_eq!(resolved.lan_hints, "192.168.1.10:48989");
        assert!(resolved.invite_url.starts_with(&format!("{base2}join#{room}.{host_id}.{host_key}.")));
        let https_url = super::build_invite_url_from_resolved_code(
            "https://atipiu.org:8443/piulink/",
            &resolved.room,
            &resolved.host_id,
            &resolved.host_key,
            &resolved.lan_hints,
        )
        .unwrap();
        let parsed = super::parse_access_invite(&https_url).unwrap();
        assert_eq!(parsed.hints, "192.168.1.10:48989");
        assert!(!parsed.lan_only);
        let _ = t1.join();
        let _ = t2.join();

        // Concurrent racing: slow server 1 (2s delay) must not block fast server 2.
        let slow_srv = TcpListener::bind("127.0.0.1:0").unwrap();
        let slow_addr = slow_srv.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = slow_srv.accept() {
                read_http_post(&mut s);
                std::thread::sleep(Duration::from_secs(2));
                let _ = s.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                let _ = s.flush();
            }
        });
        let fast_srv = TcpListener::bind("127.0.0.1:0").unwrap();
        let fast_addr = fast_srv.local_addr().unwrap();
        let room_c2 = room.clone();
        let host_key_c2 = host_key.clone();
        let t_fast = std::thread::spawn(move || {
            if let Ok((mut s, _)) = fast_srv.accept() {
                read_http_post(&mut s);
                let body = format!(
                    r#"{{"room":"{room_c2}","hostId":"{host_id}","hostKey":"{host_key_c2}","addresses":["192.168.1.10"],"lanHints":"192.168.1.10"}}"#
                );
                let _ = s.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .as_bytes(),
                );
                let _ = s.flush();
            }
        });
        let started = Instant::now();
        let fast_base = format!("http://{fast_addr}/piulink/");
        let raced = resolve_remote_code_on_bases(
            &[format!("http://{slow_addr}/piulink/"), fast_base.clone()],
            "123456789",
        )
        .unwrap();
        assert_eq!(raced.service_base, fast_base);
        assert!(started.elapsed() < Duration::from_millis(1200));
        let _ = t_fast.join();

        // 429 friendly message check.
        let srv3 = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr3 = srv3.local_addr().unwrap();
        let t3 = std::thread::spawn(move || {
            if let Ok((mut s, _)) = srv3.accept() {
                read_http_post(&mut s);
                let _ = s.write_all(
                    b"HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                let _ = s.flush();
            }
        });
        let err = resolve_remote_code_on_bases(&[format!("http://{addr3}/piulink/")], "123456789")
            .unwrap_err();
        assert_eq!(err, "查询过于频繁，请稍后重试");
        let _ = t3.join();
    }
}
