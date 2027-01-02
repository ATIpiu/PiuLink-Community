use crate::{
    devices::{DirectInviteError, Endpoint, Invite},
    native_files::FileRoute,
    native_session::identity::{invite_credentials, InviteCredentials},
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rand::{rngs::OsRng, RngCore};
use rsa::{
    pkcs1::DecodeRsaPrivateKey,
    pkcs8::{DecodePrivateKey, DecodePublicKey},
    traits::PublicKeyParts,
    Oaep, Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, OnceLock, TryLockError,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use zeroize::Zeroizing;

mod native;

const CANCELLED: &str = "操作已取消。";
const DIRECTORY_TIMEOUT: Duration = Duration::from_secs(6);
const DIRECTORY_LIMIT: u64 = 4096;
const MAX_RETAINED_TUNNELS: usize = 4;

pub(crate) struct Route {
    address: String,
    host_id: Uuid,
    host_key: Option<String>,
    access_secret: Option<Zeroizing<String>>,
    tunnel: Option<Arc<native::Tunnel>>,
}

impl Route {
    // A file receiver can own the failed tunnel long after the stream ends.
    // Only retire that same generation, and keep working transfers if the
    // host is reachable. Neither the probe nor the worker join holds the lock.
    pub(crate) fn retire_unreachable(&self, cancelled: &AtomicBool) {
        let Some(tunnel) = self.tunnel.as_ref() else { return };
        if cancelled.load(Ordering::Acquire)
            || (tunnel.is_live() && Invite::tunnel_responds(self.host_id, tunnel.address()))
        {
            return;
        }
        let stale = {
            let Ok(mut map) = lock_active(active_tunnels(), cancelled) else { return };
            if !map.get(&self.host_id).is_some_and(|entry| Arc::ptr_eq(&entry.tunnel, tunnel)) {
                return;
            }
            map.remove(&self.host_id)
        };
        if let Some(entry) = stale {
            entry.tunnel.stop();
        }
    }

    pub(crate) fn disconnected(&self) -> bool {
        self.tunnel.as_ref().is_some_and(|t| !t.is_live())
    }

    pub(crate) fn address(&self) -> &str {
        &self.address
    }

    pub(crate) fn host_id(&self) -> Uuid {
        self.host_id
    }

    pub(crate) fn host_key(&self) -> Option<&str> {
        self.host_key.as_deref()
    }

    pub(crate) fn access_secret(&self) -> Option<&str> {
        self.access_secret.as_deref().map(String::as_str)
    }

    pub(crate) fn forwarded_companion_port(&self) -> Option<u16> {
        self.tunnel.as_ref().map(|_| crate::native_session::COMPANION_PORT)
    }

    pub(crate) fn file_route(&self) -> Option<FileRoute> {
        self.tunnel.as_ref().and_then(|tunnel| tunnel.file_route())
    }
}

struct Active {
    invite_digest: [u8; 32],
    // Keep a strong reference so an established P2P tunnel survives stream disconnect
    // and is reused immediately until app exit, link drop, or LRU eviction.
    tunnel: Arc<native::Tunnel>,
    last_used: Instant,
    recheck: bool,
}

fn evict_inactive_and_overflow(active: &mut HashMap<Uuid, Active>) {
    active.retain(|_, item| item.tunnel.is_live());
    while active.len() >= MAX_RETAINED_TUNNELS {
        // Evict the least-recently-used idle tunnel (no active stream or file transfer holding it).
        let oldest_idle = active
            .iter()
            .filter(|(_, item)| Arc::strong_count(&item.tunnel) == 1)
            .min_by_key(|(_, item)| item.last_used)
            .map(|(id, _)| *id);
        match oldest_idle {
            Some(id) => {
                active.remove(&id);
            }
            None => break,
        }
    }
}

fn active_tunnels() -> &'static Mutex<HashMap<Uuid, Active>> {
    static ACTIVE: OnceLock<Mutex<HashMap<Uuid, Active>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn live_loopback(endpoint: &str) -> bool {
    let Ok(addr) = endpoint.trim().parse::<std::net::SocketAddrV4>() else {
        return false;
    };
    addr.ip().is_loopback()
        && addr.port() == crate::devices::DEFAULT_PORT
        && active_tunnels().lock().is_ok_and(|map| map.values().any(|entry| {
            entry.tunnel.address() == *addr.ip() && entry.tunnel.is_live()
        }))
}

/// Evict idle cached P2P tunnels before reconnecting so a network/Wi-Fi bounce
/// does not keep reusing a dead UDP/QUIC socket until its keepalive expires.
pub(crate) fn invalidate_idle_tunnels() {
    if let Ok(mut active) = active_tunnels().lock() {
        active.retain(|_, item| {
            item.recheck = true;
            item.tunnel.is_live() && Arc::strong_count(&item.tunnel) > 1
        });
    }
}

pub(crate) fn resolve(link: &str, cached: &str, cancelled: &AtomicBool) -> Result<Route, String> {
    let invite = Invite::parse(link)?;
    let invite_digest: [u8; 32] = Sha256::digest(link.trim().as_bytes()).into();
    let active_map = active_tunnels();
    // If the network disappeared after a successful final frame, the
    // receiver can still own a live-looking QUIC worker. Recheck before
    // returning its address. Never hold the cache lock during network I/O.
    let retained = {
        let active = lock_active(active_map, cancelled)?;
        active.get(&invite.host_id)
            .filter(|entry| entry.recheck && entry.invite_digest == invite_digest)
            .map(|entry| Arc::clone(&entry.tunnel))
    };
    if let Some(tunnel) = retained {
        let cached = make_route(&invite, String::new(), Some(Arc::clone(&tunnel)));
        cached.retire_unreachable(cancelled);
        if let Some(entry) = lock_active(active_map, cancelled)?.get_mut(&invite.host_id) {
            if Arc::ptr_eq(&tunnel, &entry.tunnel) {
                entry.recheck = false;
            }
        }
    }
    {
        let mut active = lock_active(active_map, cancelled)?;
        active.retain(|_, item| item.tunnel.is_live());
        if let Some(entry) = active.get_mut(&invite.host_id) {
            if entry.invite_digest == invite_digest {
                entry.last_used = Instant::now();
                let live = Arc::clone(&entry.tunnel);
                return Ok(make_route(
                    &invite,
                    format!("{}:{}", live.address(), crate::devices::DEFAULT_PORT),
                    Some(live),
                ));
            }
            if Arc::strong_count(&entry.tunnel) > 1 {
                return Err("此设备的另一条邀请仍在使用。请先关闭原来的串流或文件传输。".into());
            }
            // Previous tunnel is idle; replace it with the new invitation below.
            active.remove(&invite.host_id);
        }
    }

    // v1/resolve is strictly an optional direct-route accelerator; only cancellation
    // or an explicit hostId mismatch returns Invalid, while 404/429/5xx/empty/timeout
    // soft-fallback as Unavailable into v2 P2P hole-punching below.
    match invite.resolve_direct(cached, cancelled) {
        Ok(endpoint) => return Ok(make_route(&invite, endpoint.moonlight_target(), None)),
        Err(DirectInviteError::Invalid(message)) => return Err(message),
        Err(DirectInviteError::Unavailable) => {}
    }
    let tunnel = Arc::new(connect(&invite, cancelled)?);
    let mut active = lock_active(active_map, cancelled)?;
    active.retain(|_, item| item.tunnel.is_live());
    if let Some(entry) = active.get_mut(&invite.host_id) {
        if entry.invite_digest == invite_digest {
            entry.last_used = Instant::now();
            let live = Arc::clone(&entry.tunnel);
            return Ok(make_route(
                &invite,
                format!("{}:{}", live.address(), crate::devices::DEFAULT_PORT),
                Some(live),
            ));
        }
        if Arc::strong_count(&entry.tunnel) > 1 {
            return Err("此设备的另一条邀请仍在使用。请先关闭原来的串流或文件传输。".into());
        }
        active.remove(&invite.host_id);
    }
    evict_inactive_and_overflow(&mut active);
    let address = format!("{}:{}", tunnel.address(), crate::devices::DEFAULT_PORT);
    active.insert(
        invite.host_id,
        Active {
            invite_digest,
            tunnel: Arc::clone(&tunnel),
            last_used: Instant::now(),
            recheck: false,
        },
    );
    Ok(make_route(&invite, address, Some(tunnel)))
}

fn lock_active<'a>(
    active: &'a Mutex<HashMap<Uuid, Active>>,
    cancelled: &AtomicBool,
) -> Result<std::sync::MutexGuard<'a, HashMap<Uuid, Active>>, String> {
    loop {
        check(cancelled)?;
        match active.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(50)),
            Err(TryLockError::Poisoned(_)) => return Err("无法读取邀请连接状态。".into()),
        }
    }
}

fn make_route(invite: &Invite<'_>, address: String, tunnel: Option<Arc<native::Tunnel>>) -> Route {
    Route {
        address,
        host_id: invite.host_id,
        host_key: invite.host_key.map(str::to_owned),
        access_secret: invite
            .access_secret
            .map(|secret| Zeroizing::new(secret.to_owned())),
        tunnel,
    }
}

fn check(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err(CANCELLED.into())
    } else {
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PeerInfo {
    cert: String,
    public_direct: Option<String>,
}

#[derive(Serialize)]
struct Offer<'a> {
    id: &'a str,
    time: i64,
    wrapped: String,
    cert: String,
    signature: String,
}

#[derive(Deserialize)]
struct Opened {
    ticket: String,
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

struct RequestFailure {
    prio: u8,
    msg: String,
    status: Option<u16>,
    server_now: Option<i64>,
}

fn map_status_failure(code: u16, server_now: Option<i64>) -> RequestFailure {
    let (prio, msg) = match code {
        401 => (
            3,
            "邀请凭据被拒绝（HTTP 401）。请在被控电脑重新复制邀请链接。".into(),
        ),
        403 => (
            3,
            "主机的公网入口未开启（HTTP 403）。请在对方电脑上开启「允许公网直连」，或在同一局域网重试。"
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
    };
    RequestFailure {
        prio,
        msg,
        status: Some(code),
        server_now,
    }
}

fn request_single<T: DeserializeOwned>(
    service_base: &str,
    room: &str,
    action: &str,
    body: Option<&serde_json::Value>,
) -> Result<(T, Option<i64>), RequestFailure> {
    let client: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(DIRECTORY_TIMEOUT))
        .proxy(None)
        .build()
        .into();
    let header = Zeroizing::new(format!("Bearer {room}"));
    let mut header = ureq::http::HeaderValue::from_str(&header).map_err(|_| RequestFailure {
        prio: 3,
        msg: "邀请凭据无效。".to_owned(),
        status: None,
        server_now: None,
    })?;
    header.set_sensitive(true);
    let req = client
        .post(format!("{service_base}v2/{action}"))
        .header("Authorization", header);
    let response = if let Some(body) = body {
        req.send_json(body)
    } else {
        req.send_empty()
    };
    let reply = match response {
        Ok(reply) => reply,
        Err(ureq::Error::StatusCode(code)) => return Err(map_status_failure(code, None)),
        Err(err) => {
            return Err(RequestFailure {
                prio: 0,
                msg: format!("暂时无法访问邀请服务（{err}）。请检查本机网络，然后重试。"),
                status: None,
                server_now: None,
            })
        }
    };
    let server_now = reply
        .headers()
        .get("Date")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_http_date_unix);
    if !reply.status().is_success() {
        return Err(map_status_failure(reply.status().as_u16(), server_now));
    }
    let parsed = reply
        .into_body()
        .into_with_config()
        .limit(DIRECTORY_LIMIT)
        .read_json()
        .map_err(|err| RequestFailure {
            prio: 1,
            msg: format!("邀请服务返回了无效的直连信息（{err}）。"),
            status: Some(200),
            server_now,
        })?;
    Ok((parsed, server_now))
}

fn race_identity(
    candidates: &[String],
    room: &str,
    cancelled: &AtomicBool,
) -> Result<(String, PeerInfo, Option<(i64, Instant)>), String> {
    check(cancelled)?;
    let (tx, rx) =
        mpsc::channel::<Result<(String, PeerInfo, Option<(i64, Instant)>), (u8, String)>>();
    let room_owned = Zeroizing::new(room.to_owned());
    let total = candidates.len();
    for base in candidates {
        let tx = tx.clone();
        let base = base.clone();
        let room_owned = room_owned.clone();
        thread::spawn(move || {
            let res = request_single::<PeerInfo>(&base, room_owned.as_str(), "identity", None)
                .map(|(peer, server_now)| {
                    (base, peer, server_now.map(|unix| (unix, Instant::now())))
                })
                .map_err(|f| (f.prio, f.msg));
            let _ = tx.send(res);
        });
    }
    drop(tx);

    let mut remaining = total;
    let mut best_err: Option<(u8, String)> = None;
    loop {
        check(cancelled)?;
        if remaining == 0 {
            return Err(best_err
                .map(|(_, msg)| msg)
                .unwrap_or_else(|| "暂时无法访问邀请服务。请检查本机网络，然后重试。".into()));
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Ok(winner)) => return Ok(winner),
            Ok(Err(err)) => {
                if best_err.as_ref().is_none_or(|(prio, _)| err.0 > *prio) {
                    best_err = Some(err);
                }
                remaining -= 1;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                remaining = 0;
            }
        }
    }
}

fn open_single_cancellable(
    base: &str,
    room: &str,
    body: serde_json::Value,
    cancelled: &AtomicBool,
) -> Result<Zeroizing<String>, RequestFailure> {
    if cancelled.load(Ordering::Acquire) {
        return Err(RequestFailure {
            prio: u8::MAX,
            msg: CANCELLED.into(),
            status: None,
            server_now: None,
        });
    }
    let (tx, rx) = mpsc::channel::<Result<Zeroizing<String>, RequestFailure>>();
    let base_owned = base.to_owned();
    let room_owned = Zeroizing::new(room.to_owned());
    thread::spawn(move || {
        let res = request_single::<Opened>(&base_owned, room_owned.as_str(), "open", Some(&body))
            .and_then(|(reply, server_now)| {
                let ticket = Zeroizing::new(reply.ticket);
                if ticket.len() != 64 || !ticket.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    Err(RequestFailure {
                        prio: 1,
                        msg: "邀请服务返回了无效的直连票据。".into(),
                        status: Some(200),
                        server_now,
                    })
                } else {
                    Ok(ticket)
                }
            });
        let _ = tx.send(res);
    });

    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err(RequestFailure {
                prio: u8::MAX,
                msg: CANCELLED.into(),
                status: None,
                server_now: None,
            });
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(res) => return res,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(RequestFailure {
                    prio: 0,
                    msg: "暂时无法访问邀请服务。请检查本机网络，然后重试。".into(),
                    status: None,
                    server_now: None,
                });
            }
        }
    }
}

fn open_sequential(
    ordered_servers: &[String],
    room: &str,
    server_clock: Option<(i64, Instant)>,
    peer_key: &RsaPublicKey,
    identity: &InviteCredentials,
    secret: &[u8; 32],
    cancelled: &AtomicBool,
) -> Result<(String, String, Zeroizing<String>), String> {
    let mut best_err: Option<(u8, String)> = None;
    for base in ordered_servers {
        let mut local_clock = server_clock;
        for clock_attempt in 0..2 {
            check(cancelled)?;
            let id = Uuid::new_v4().simple().to_string();
            let timestamp = match local_clock {
                Some((server_unix, captured_at)) => {
                    server_unix.saturating_add(captured_at.elapsed().as_secs() as i64)
                }
                None => SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| "本机时间无效，无法建立邀请连接。".to_owned())?
                    .as_secs() as i64,
            };
            let offer = create_offer(room, &id, timestamp, peer_key, identity, secret)?;
            let body = serde_json::to_value(&offer)
                .map_err(|_| "无法构造直连邀请请求。".to_owned())?;
            match open_single_cancellable(base, room, body, cancelled) {
                Ok(ticket) => return Ok((base.clone(), id, ticket)),
                Err(failure) => {
                    if cancelled.load(Ordering::Acquire) {
                        return Err(CANCELLED.into());
                    }
                    if clock_attempt == 0 && failure.status == Some(400) {
                        if let Some(unix) = failure.server_now {
                            local_clock = Some((unix, Instant::now()));
                            continue;
                        }
                    }
                    if best_err
                        .as_ref()
                        .is_none_or(|(best_prio, _)| failure.prio > *best_prio)
                    {
                        best_err = Some((failure.prio, failure.msg));
                    }
                    break;
                }
            }
        }
    }
    Err(best_err
        .map(|(_, msg)| msg)
        .unwrap_or_else(|| "暂时无法访问邀请服务。请检查本机网络，然后重试。".into()))
}

fn connect(invite: &Invite<'_>, cancelled: &AtomicBool) -> Result<native::Tunnel, String> {
    let candidates = crate::devices::candidate_rendezvous_servers(&invite.service_base());
    let (winning_identity_base, peer, server_clock) =
        race_identity(&candidates, invite.room, cancelled)?;
    let public_direct = invite.host_key.and(peer.public_direct.as_deref());
    if public_direct == Some("disabled") {
        return Err(
            "主机的公网入口未开启。请在对方电脑上开启「允许公网直连」，或在同一局域网重试。".into(),
        );
    }
    let id_text = invite.host_id.to_string();
    let identity = invite_credentials(&id_text, cancelled)?;
    let peer_key = validate_peer(
        &peer.cert,
        invite.host_key,
        identity.pin.as_ref().map(AsRef::as_ref),
    )?;
    let mut secret = Zeroizing::new([0u8; 32]);
    OsRng
        .try_fill_bytes(secret.as_mut())
        .map_err(|_| "无法生成直连会话密钥。".to_owned())?;
    let mut ordered_servers = Vec::with_capacity(candidates.len());
    ordered_servers.push(winning_identity_base.clone());
    for base in candidates {
        if base != winning_identity_base {
            ordered_servers.push(base);
        }
    }
    let address = loopback_for_host(invite.host_id);
    let mut punch_result = Err(native::Failure::Negotiation("not started".into()));
    for attempt in 0..2 {
        if attempt > 0 {
            check(cancelled)?;
            thread::sleep(Duration::from_millis(350));
            OsRng
                .try_fill_bytes(secret.as_mut())
                .map_err(|_| "无法生成直连会话密钥。".to_owned())?;
        }
        let (winning_base, winning_id, ticket) = open_sequential(
            &ordered_servers,
            invite.room,
            server_clock,
            &peer_key,
            &identity,
            &secret,
            cancelled,
        )?;
        match native::Tunnel::start(
            &winning_base,
            &winning_id,
            &ticket,
            &secret,
            address,
            cancelled,
        ) {
            Ok(tun) => {
                punch_result = Ok(tun);
                break;
            }
            Err(native::Failure::Negotiation(detail)) if attempt == 0 && !cancelled.load(Ordering::Acquire) => {
                punch_result = Err(native::Failure::Negotiation(detail));
                continue;
            }
            Err(other) => {
                punch_result = Err(other);
                break;
            }
        }
    }
    let route = punch_result.map_err(|failure| -> String { match failure {
        native::Failure::Cancelled => CANCELLED.into(),
        native::Failure::LocalPortConflict(detail) => {
            format!("P2P 通道已建立，但本机转发端口被占用或无权绑定（{detail}）。常见原因是本机正在运行 PiuLink Host / 被控端服务（占用了 48984 / 48989 / 49010 等端口）；请先停止本机被控端服务后重试。")
        }
        native::Failure::Negotiation(detail) if public_direct == Some("enabled") => {
            format!("主机报告公网入口已开启，但本次 P2P 打洞未成功（{detail}）。请检查当前网络是否允许 UDP，或切换网络重试。如果愿意给个机会的话，请先升级到最新版本；若问题仍然存在，欢迎加 QQ 群 1132220579 @群主定向微调。")
        }
        native::Failure::Negotiation(detail) => {
            format!("本次 P2P 打洞未成功（{detail}）。请检查对方电脑的「允许公网直连」，或切换网络重试。如果愿意给个机会的话，请先升级到最新版本；若问题仍然存在，欢迎加 QQ 群 1132220579 @群主定向微调。")
        }
    } })?;
    check(cancelled)?;
    let endpoint = Endpoint {
        host: IpAddr::V4(address).to_string(),
        port: crate::devices::DEFAULT_PORT,
    };
    let verified = invite.verify_route(&endpoint);
    check(cancelled)?;
    if !verified || !route.is_live() {
        return Err("直连通道已建立，但未能确认通道里的主机。请使用对方电脑当前的邀请。".into());
    }
    Ok(route)
}

fn validate_peer(
    cert: &str,
    host_key: Option<&str>,
    prior_pin: Option<&[u8]>,
) -> Result<RsaPublicKey, String> {
    use x509_parser::parse_x509_certificate;
    let invalid = || "邀请服务提供的主机证书无效。".to_owned();
    let der = STANDARD.decode(cert).map_err(|_| invalid())?;
    if prior_pin.is_some_and(|previous| !bool::from(previous.ct_eq(&der))) {
        return Err("邀请服务返回的主机证书与已保存的配对不符。".into());
    }
    let (rest, certificate) = parse_x509_certificate(&der).map_err(|_| invalid())?;
    if !rest.is_empty() {
        return Err(invalid());
    }
    let spki = certificate.public_key().raw;
    let digest = Sha256::digest(spki);
    if host_key
        .is_some_and(|key| !bool::from(format!("{digest:X}").as_bytes().ct_eq(key.as_bytes())))
    {
        return Err("邀请服务返回的主机证书与邀请中的主机标识不符。".into());
    }
    let key = RsaPublicKey::from_public_key_der(spki).map_err(|_| invalid())?;
    if !(2048..=4096).contains(&key.n().bits()) {
        return Err(invalid());
    }
    Ok(key)
}

fn create_offer<'a>(
    room: &str,
    id: &'a str,
    time: i64,
    peer_key: &RsaPublicKey,
    identity: &InviteCredentials,
    secret: &[u8; 32],
) -> Result<Offer<'a>, String> {
    let invalid = || "本机串流证书无法签署邀请请求。".to_owned();
    let cert = rustls_pemfile::certs(&mut identity.certificate.as_slice())
        .next()
        .ok_or_else(invalid)?
        .map_err(|_| invalid())?;
    let key = rustls_pemfile::private_key(&mut identity.private_key.as_slice())
        .map_err(|_| invalid())?
        .ok_or_else(invalid)?;
    let key = match key {
        rustls::pki_types::PrivateKeyDer::Pkcs1(key) => {
            RsaPrivateKey::from_pkcs1_der(key.secret_pkcs1_der()).map_err(|_| invalid())?
        }
        rustls::pki_types::PrivateKeyDer::Pkcs8(key) => {
            RsaPrivateKey::from_pkcs8_der(key.secret_pkcs8_der()).map_err(|_| invalid())?
        }
        _ => return Err(invalid()),
    };
    let wrapped = peer_key
        .encrypt(&mut OsRng, Oaep::new::<Sha256>(), secret)
        .map_err(|_| "无法用主机证书加密邀请请求。".to_owned())?;
    let wrapped = STANDARD.encode(wrapped);
    let transcript = Zeroizing::new(format!("piulink-punch-v2\n{room}\n{id}\n{time}\n{wrapped}"));
    let signature = key
        .sign(
            Pkcs1v15Sign::new::<Sha256>(),
            &Sha256::digest(transcript.as_bytes()),
        )
        .map_err(|_| invalid())?;
    Ok(Offer {
        id,
        time,
        wrapped,
        cert: STANDARD.encode(cert),
        signature: STANDARD.encode(signature),
    })
}

fn loopback_for_host(host_id: Uuid) -> Ipv4Addr {
    let tag = Sha256::digest(host_id.to_string());
    Ipv4Addr::new(127, 1 + tag[0] % 254, tag[1], 1 + tag[2] % 254)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_session::identity::synthetic_credentials;

    #[test]
    fn cert_bound_invitation_signs_and_wraps_the_lease_secret() {
        let identity = synthetic_credentials().expect("in-memory RSA identity");
        let certificate = rustls_pemfile::certs(&mut identity.certificate.as_slice())
            .next()
            .unwrap()
            .unwrap();
        let encoded = STANDARD.encode(certificate.as_ref());
        let (_, parsed) = x509_parser::parse_x509_certificate(certificate.as_ref()).unwrap();
        let fingerprint = format!("{:X}", Sha256::digest(parsed.public_key().raw));
        let peer = validate_peer(&encoded, Some(&fingerprint), Some(certificate.as_ref())).unwrap();
        assert!(validate_peer(&encoded, Some(&"F".repeat(64)), None).is_err());
        assert!(validate_peer(&encoded, Some(&fingerprint), Some(b"other host")).is_err());
        let room = "a".repeat(64);
        let id = "023e8381d2894c01ac62bf29a49351e0";
        let secret = [0x3a; 32];
        let signed = create_offer(&room, id, 123, &peer, &identity, &secret).unwrap();
        let transcript = format!("piulink-punch-v2\n{room}\n{id}\n123\n{}", signed.wrapped);
        let wrapped = STANDARD.decode(signed.wrapped).unwrap();
        let signature = STANDARD.decode(signed.signature).unwrap();
        peer.verify(
            Pkcs1v15Sign::new::<Sha256>(),
            &Sha256::digest(transcript),
            &signature,
        )
        .unwrap();
        let key = rustls_pemfile::private_key(&mut identity.private_key.as_slice())
            .unwrap()
            .unwrap();
        let rsa = RsaPrivateKey::from_pkcs8_der(key.secret_der()).unwrap();
        assert_eq!(
            rsa.decrypt(Oaep::new::<Sha256>(), &wrapped).unwrap(),
            secret
        );
    }

    #[test]
    fn parse_http_date_supports_imf_rfc850_and_asctime() {
        assert_eq!(
            parse_http_date_unix("Fri, 18 Dec 2026 16:37:42 GMT"),
            Some(1_797_611_862)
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
    }
}
