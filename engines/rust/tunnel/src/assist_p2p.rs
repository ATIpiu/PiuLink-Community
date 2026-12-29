use crate::{quic, stun, Role};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket as StdUdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc as std_mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpStream, UdpSocket},
    sync::{mpsc, oneshot},
};

type HmacSha256 = Hmac<Sha256>;

const PUNCH_MAGIC: &[u8; 8] = b"PLASTP2P";
const KIND_PING: u8 = 1;
const KIND_ACK: u8 = 2;
const KIND_KEEPALIVE: u8 = 3;
const PUNCH_FRAME_LEN: usize = 8 + 1 + 1 + 8 + 16; // magic + kind + role + nonce + tag16

const DEFAULT_STUN_SERVERS: &[(&str, u16)] = &[
    ("piulink.atipiu.org", 3478),
    ("stun.hitv.com", 3478),
    ("stun.chat.bilibili.com", 3478),
    ("stun.cloudflare.com", 3478),
    ("stun.l.google.com", 19302),
];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerOffer {
    pub candidates: Vec<String>,
    pub fingerprint: String,
    #[serde(default)]
    pub secret: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalOffer {
    pub candidates: Vec<String>,
    pub fingerprint: String,
    pub secret: String,
}

#[derive(Clone, Debug)]
pub struct AssistP2pReady {
    pub local_port: u16,
    pub peer: String,
}

pub struct AssistP2pHandle {
    stop_tx: Option<oneshot::Sender<()>>,
    cancelled: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl AssistP2pHandle {
    pub fn stop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for AssistP2pHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

fn physical_ipv4_candidates() -> Vec<crate::net_iface::V4IfaceAddr> {
    crate::net_iface::enumerate_physical_interfaces()
        .ipv4
        .into_iter()
        .filter(|iface| crate::net_iface::usable(IpAddr::V4(iface.ip)))
        .collect()
}

fn gather_local_ipv4s() -> Vec<Ipv4Addr> {
    let mut ips: Vec<Ipv4Addr> = physical_ipv4_candidates()
        .into_iter()
        .map(|iface| iface.ip)
        .collect();
    if !ips.is_empty() {
        return ips;
    }
    for target in ["piulink.atipiu.org:8443", "223.5.5.5:53", "1.1.1.1:53"] {
        if let Ok(sock) = StdUdpSocket::bind("0.0.0.0:0") {
            if sock.connect(target).is_ok() {
                if let Ok(SocketAddr::V4(v4)) = sock.local_addr() {
                    let ip = *v4.ip();
                    if crate::net_iface::usable(IpAddr::V4(ip)) && !ips.contains(&ip) {
                        ips.push(ip);
                    }
                }
            }
        }
    }
    #[cfg(test)]
    if ips.is_empty() {
        ips.push(Ipv4Addr::LOCALHOST);
    }
    ips
}

fn bind_unbound_udp_socket() -> std::io::Result<UdpSocket> {
    let std_sock = StdUdpSocket::bind("0.0.0.0:0")?;
    crate::net_iface::disable_udp_connreset(&std_sock);
    std_sock.set_nonblocking(true)?;
    UdpSocket::from_std(std_sock)
}

async fn bind_physical_udp_socket() -> std::io::Result<(UdpSocket, bool)> {
    for iface in physical_ipv4_candidates() {
        let bind_addr = SocketAddr::new(IpAddr::V4(iface.ip), 0);
        if let Ok(std_sock) = StdUdpSocket::bind(bind_addr) {
            crate::net_iface::disable_udp_connreset(&std_sock);
            #[cfg(windows)]
            crate::net_iface::set_windows_unicast_if_v4(&std_sock, iface.if_index);
            if std_sock.set_nonblocking(true).is_ok() {
                if let Ok(sock) = UdpSocket::from_std(std_sock) {
                    return Ok((sock, true));
                }
            }
        }
    }
    bind_unbound_udp_socket().map(|sock| (sock, false))
}

async fn bind_and_gather_candidates() -> std::io::Result<(Arc<UdpSocket>, Vec<String>)> {
    let (sock, bound_physical) = bind_physical_udp_socket().await?;
    let (candidates, got_stun) = gather_candidates(&sock).await;
    if !got_stun && bound_physical {
        if let Ok(fallback_sock) = bind_unbound_udp_socket() {
            let (fallback_cands, fallback_got_stun) = gather_candidates(&fallback_sock).await;
            if fallback_got_stun {
                return Ok((Arc::new(fallback_sock), fallback_cands));
            }
        }
    }
    Ok((Arc::new(sock), candidates))
}

async fn stun_probe_udp(sock: &UdpSocket, server: SocketAddr, timeout: Duration) -> Option<SocketAddr> {
    let txid: [u8; 12] = rand::random();
    let req = stun::build_binding_request(txid);
    sock.send_to(&req, server).await.ok()?;
    let mut buf = [0u8; 512];
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        let Ok(Ok((n, from))) = tokio::time::timeout(left, sock.recv_from(&mut buf)).await else {
            break;
        };
        if from == server {
            if let Some(mapped) = stun::parse_binding_response(&buf[..n], &txid) {
                return Some(mapped);
            }
        }
    }
    None
}

async fn gather_candidates(sock: &UdpSocket) -> (Vec<String>, bool) {
    let local_port = sock.local_addr().map(|a| a.port()).unwrap_or(0);
    let mut seen: HashSet<SocketAddr> = HashSet::new();
    let mut out = Vec::new();
    let mut got_stun = false;

    for ip in gather_local_ipv4s() {
        let addr = SocketAddr::new(IpAddr::V4(ip), local_port);
        if seen.insert(addr) {
            out.push(addr.to_string());
        }
    }

    for &(host, port) in DEFAULT_STUN_SERVERS {
        if let Some(server) = stun::resolve_ipv4_addr(host, port).await {
            if let Some(mapped) = stun_probe_udp(sock, server, Duration::from_millis(650)).await {
                got_stun = true;
                if seen.insert(mapped) {
                    out.push(mapped.to_string());
                }
                break;
            }
        }
    }

    (out, got_stun)
}

fn build_punch_packet(secret: &[u8; 32], kind: u8, role: Role, nonce: u64) -> [u8; PUNCH_FRAME_LEN] {
    let mut buf = [0u8; PUNCH_FRAME_LEN];
    buf[..8].copy_from_slice(PUNCH_MAGIC);
    buf[8] = kind;
    buf[9] = match role {
        Role::Source => 1,
        Role::Host => 2,
    };
    buf[10..18].copy_from_slice(&nonce.to_be_bytes());
    let mut mac = <HmacSha256 as Mac>::new_from_slice(secret).expect("HMAC key length");
    mac.update(&buf[..18]);
    let tag = mac.finalize().into_bytes();
    buf[18..34].copy_from_slice(&tag[..16]);
    buf
}

fn parse_punch_packet(secret: &[u8; 32], data: &[u8], expected_peer_role: Role) -> Option<(u8, u64)> {
    if data.len() != PUNCH_FRAME_LEN || &data[..8] != PUNCH_MAGIC {
        return None;
    }
    let expected_byte = match expected_peer_role {
        Role::Source => 1,
        Role::Host => 2,
    };
    if data[9] != expected_byte {
        return None;
    }
    let mut mac = <HmacSha256 as Mac>::new_from_slice(secret).ok()?;
    mac.update(&data[..18]);
    let tag = mac.finalize().into_bytes();
    if subtle::ConstantTimeEq::ct_eq(&tag[..16], &data[18..34]).unwrap_u8() != 1 {
        return None;
    }
    let nonce = u64::from_be_bytes(data[10..18].try_into().ok()?);
    Some((data[8], nonce))
}

const MAX_EXPANDED_CANDIDATES: usize = 160;

fn expand_candidates(raw: &[String]) -> Vec<SocketAddr> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut public_bases = Vec::new();
    for item in raw {
        if let Ok(addr) = item.trim().parse::<SocketAddr>() {
            if seen.insert(addr) {
                out.push(addr);
            }
            if !is_rfc1918(addr.ip()) && !addr.ip().is_loopback() {
                public_bases.push(addr);
            }
        }
    }
    // Symmetric/CGNAT port allocations frequently drift upward OR downward by 4..64+
    // ports (dual-pool / decrementing CGNAT) between the STUN probe and peer destination.
    // Interleave symmetric +step/-step by increasing distance from base port.
    let mut deltas = Vec::with_capacity(128);
    for step in 1i32..=64i32 {
        deltas.push(step);
        deltas.push(-step);
    }
    'outer: for delta in deltas {
        for &addr in &public_bases {
            if out.len() >= MAX_EXPANDED_CANDIDATES {
                break 'outer;
            }
            let p = addr.port() as i32 + delta;
            if (1024..=65535).contains(&p) {
                let extra = SocketAddr::new(addr.ip(), p as u16);
                if seen.insert(extra) {
                    out.push(extra);
                }
            }
        }
    }
    out
}

fn is_rfc1918(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 10
                || (o[0] == 172 && (16..=31).contains(&o[1]))
                || (o[0] == 192 && o[1] == 168)
        }
        IpAddr::V6(_) => false,
    }
}

fn decode_secret(b64: &str) -> Result<[u8; 32], String> {
    let bytes = URL_SAFE_NO_PAD
        .decode(b64.trim())
        .map_err(|e| format!("invalid transport secret: {e}"))?;
    if bytes.len() != 32 {
        return Err(format!("expected 32-byte secret, got {}", bytes.len()));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

pub fn random_secret_b64() -> String {
    let bytes: [u8; 32] = rand::random();
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Starts a host-side P2P endpoint that forwards accepted QUIC bi-streams to `127.0.0.1:<target_port>`.
/// Returns `(LocalOffer, AssistP2pHandle, ready_rx)` immediately after gathering local candidates.
pub fn start_host_session(
    peer_offer: PeerOffer,
    target_port: u16,
    on_ready: impl FnOnce(Result<AssistP2pReady, String>) + Send + 'static,
) -> Result<(LocalOffer, AssistP2pHandle), String> {
    let secret = if peer_offer.secret.is_empty() {
        return Err("missing transport secret in peer offer".into());
    } else {
        decode_secret(&peer_offer.secret)?
    };
    let cert = quic::generate_ephemeral_cert()?;
    let fingerprint = cert.fingerprint.clone();

    let (offer_tx, offer_rx) = std_mpsc::channel::<Result<LocalOffer, String>>();
    let (stop_tx, stop_rx) = oneshot::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancel_worker = cancelled.clone();

    let worker = thread::Builder::new()
        .name("assist-p2p-host".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                let _ = offer_tx.send(Err("create tokio runtime failed".into()));
                return;
            };
            rt.block_on(async move {
                let (sock, candidates) = match bind_and_gather_candidates().await {
                    Ok(pair) => pair,
                    Err(e) => {
                        let _ = offer_tx.send(Err(format!("bind UDP failed: {e}")));
                        return;
                    }
                };
                let local_offer = LocalOffer {
                    candidates,
                    fingerprint,
                    secret: peer_offer.secret.clone(),
                };
                let _ = offer_tx.send(Ok(local_offer));

                run_p2p_session(
                    Role::Host,
                    sock,
                    secret,
                    peer_offer.candidates,
                    peer_offer.fingerprint,
                    Some(cert),
                    target_port,
                    cancel_worker,
                    stop_rx,
                    on_ready,
                )
                .await;
            });
        })
        .map_err(|e| format!("spawn assist-p2p-host: {e}"))?;

    let local_offer = offer_rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| "gather local P2P candidates timed out".to_string())??;

    Ok((
        local_offer,
        AssistP2pHandle {
            stop_tx: Some(stop_tx),
            cancelled,
            worker: Some(worker),
        },
    ))
}

/// Starts a source-side P2P endpoint that waits for `PeerOffer` via `peer_rx` and exposes a local TCP port.
pub fn start_source_session(
    secret_b64: String,
    peer_rx: oneshot::Receiver<PeerOffer>,
    on_offer: impl FnOnce(Result<LocalOffer, String>) + Send + 'static,
    on_ready: impl FnOnce(Result<AssistP2pReady, String>) + Send + 'static,
) -> Result<AssistP2pHandle, String> {
    let secret = decode_secret(&secret_b64)?;
    let cert = quic::generate_ephemeral_cert()?;
    let fingerprint = cert.fingerprint.clone();
    let (stop_tx, stop_rx) = oneshot::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancel_worker = cancelled.clone();

    let worker = thread::Builder::new()
        .name("assist-p2p-source".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                on_offer(Err("create tokio runtime failed".into()));
                return;
            };
            rt.block_on(async move {
                let (sock, candidates) = match bind_and_gather_candidates().await {
                    Ok(pair) => pair,
                    Err(e) => {
                        on_offer(Err(format!("bind UDP failed: {e}")));
                        return;
                    }
                };
                on_offer(Ok(LocalOffer {
                    candidates,
                    fingerprint,
                    secret: secret_b64,
                }));

                let Ok(peer_offer) = peer_rx.await else {
                    on_ready(Err("cancelled before peer offer".into()));
                    return;
                };

                run_p2p_session(
                    Role::Source,
                    sock,
                    secret,
                    peer_offer.candidates,
                    peer_offer.fingerprint,
                    None,
                    0,
                    cancel_worker,
                    stop_rx,
                    on_ready,
                )
                .await;
            });
        })
        .map_err(|e| format!("spawn assist-p2p-source: {e}"))?;

    Ok(AssistP2pHandle {
        stop_tx: Some(stop_tx),
        cancelled,
        worker: Some(worker),
    })
}

#[allow(clippy::too_many_arguments)]
async fn run_p2p_session(
    role: Role,
    sock: Arc<UdpSocket>,
    secret: [u8; 32],
    peer_candidates: Vec<String>,
    peer_fingerprint: String,
    host_cert: Option<quic::EphemeralCert>,
    target_port: u16,
    cancelled: Arc<AtomicBool>,
    mut stop_rx: oneshot::Receiver<()>,
    on_ready: impl FnOnce(Result<AssistP2pReady, String>) + Send + 'static,
) {
    let targets = expand_candidates(&peer_candidates);
    if targets.is_empty() {
        on_ready(Err("no valid peer UDP candidates".into()));
        return;
    }
    let peer_role = match role {
        Role::Source => Role::Host,
        Role::Host => Role::Source,
    };

    let punch_deadline = Instant::now() + Duration::from_secs(5);
    let mut nonce: u64 = 1;
    let mut seen_nonces: HashSet<(u8, u64)> = HashSet::new();
    let mut peer_addr: Option<SocketAddr> = None;
    let mut got_ack = false;
    let mut buf = vec![0u8; 2048];
    let mut tick = tokio::time::interval(Duration::from_millis(90));

    while Instant::now() < punch_deadline && !cancelled.load(Ordering::Acquire) {
        tokio::select! {
            _ = &mut stop_rx => {
                on_ready(Err("cancelled".into()));
                return;
            }
            _ = tick.tick() => {
                let pkt = build_punch_packet(&secret, KIND_PING, role, nonce);
                nonce += 1;
                if let Some(pa) = peer_addr {
                    let _ = sock.send_to(&pkt, pa).await;
                    let ack = build_punch_packet(&secret, KIND_ACK, role, nonce);
                    let _ = sock.send_to(&ack, pa).await;
                    if got_ack {
                        break;
                    }
                } else {
                    for &t in &targets {
                        let _ = sock.send_to(&pkt, t).await;
                    }
                }
            }
            recv = sock.recv_from(&mut buf) => {
                if let Ok((n, from)) = recv {
                    if let Some((kind, peer_nonce)) = parse_punch_packet(&secret, &buf[..n], peer_role) {
                        if !seen_nonces.insert((kind, peer_nonce)) {
                            continue;
                        }
                        peer_addr = Some(from);
                        let ack = build_punch_packet(&secret, KIND_ACK, role, nonce);
                        let _ = sock.send_to(&ack, from).await;
                        if kind == KIND_ACK {
                            got_ack = true;
                            break;
                        }
                    }
                }
            }
        }
    }

    let Some(peer) = peer_addr else {
        on_ready(Err("UDP hole-punching timed out".into()));
        return;
    };

    // Send a couple more ACKs so the peer exits its punch loop promptly too.
    let final_ack = build_punch_packet(&secret, KIND_ACK, role, nonce + 1);
    for _ in 0..3 {
        let _ = sock.send_to(&final_ack, peer).await;
    }

    let local_addr = sock
        .local_addr()
        .unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 0)));
    let (to_udp_tx, mut to_udp_rx) = mpsc::channel::<Vec<u8>>(256);
    let (from_udp_tx, from_udp_rx) = mpsc::channel::<Vec<u8>>(256);
    let quic_sock = quic::Socket::new(local_addr, peer, to_udp_tx, from_udp_rx);

    let sock_send = sock.clone();
    let cancel_send = cancelled.clone();
    let send_task = tokio::spawn(async move {
        let mut keepalive = tokio::time::interval(Duration::from_secs(12));
        loop {
            tokio::select! {
                _ = keepalive.tick() => {
                    if cancel_send.load(Ordering::Acquire) { break; }
                    let ka = build_punch_packet(&secret, KIND_KEEPALIVE, role, 0);
                    let _ = sock_send.send_to(&ka, peer).await;
                }
                pkt = to_udp_rx.recv() => {
                    match pkt {
                        Some(data) => {
                            if sock_send.send_to(&data, peer).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
            }
        }
    });

    let sock_recv = sock.clone();
    let cancel_recv = cancelled.clone();
    let recv_task = tokio::spawn(async move {
        let mut rbuf = vec![0u8; 65536];
        loop {
            if cancel_recv.load(Ordering::Acquire) {
                break;
            }
            match sock_recv.recv_from(&mut rbuf).await {
                Ok((n, from)) if from == peer => {
                    if n == PUNCH_FRAME_LEN && &rbuf[..8] == PUNCH_MAGIC {
                        continue;
                    }
                    if from_udp_tx.send(rbuf[..n].to_vec()).await.is_err() {
                        break;
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    });

    let host_fp = match role {
        Role::Source => peer_fingerprint.clone(),
        Role::Host => host_cert
            .as_ref()
            .map(|c| c.fingerprint.clone())
            .unwrap_or_default(),
    };
    if cancelled.load(Ordering::Acquire) {
        send_task.abort();
        recv_task.abort();
        on_ready(Err("cancelled".into()));
        return;
    }
    let quic_fut = async {
        match role {
            Role::Source => {
                quic::connect(quic_sock, &peer_fingerprint, Duration::from_secs(30)).await
            }
            Role::Host => {
                let cert = host_cert.expect("host cert");
                quic::accept(quic_sock, cert, Duration::from_secs(30)).await
            }
        }
    };
    let quic_res = tokio::select! {
        biased;
        _ = &mut stop_rx => {
            send_task.abort();
            recv_task.abort();
            on_ready(Err("cancelled".into()));
            return;
        }
        res = quic_fut => res,
    };
    let (endpoint, connection) = match quic_res {
        Ok(pair) => pair,
        Err(e) => {
            send_task.abort();
            recv_task.abort();
            if cancelled.load(Ordering::Acquire) {
                on_ready(Err("cancelled".into()));
            } else {
                on_ready(Err(e));
            }
            return;
        }
    };

    let (client_id, expected_peer_id) = match role {
        Role::Source => ("assist-source", "assist-host"),
        Role::Host => ("assist-host", "assist-source"),
    };
    if cancelled.load(Ordering::Acquire) {
        connection.close(0u32.into(), b"cancelled");
        send_task.abort();
        recv_task.abort();
        on_ready(Err("cancelled".into()));
        return;
    }
    let auth_fut = quic::authenticate(
        &connection,
        role,
        "assist-p2p",
        client_id,
        expected_peer_id,
        &host_fp,
        &secret,
        false,
    );
    let auth_res = tokio::select! {
        biased;
        _ = &mut stop_rx => {
            connection.close(0u32.into(), b"cancelled");
            send_task.abort();
            recv_task.abort();
            on_ready(Err("cancelled".into()));
            return;
        }
        res = auth_fut => res,
    };
    if let Err(e) = auth_res {
        connection.close(0u32.into(), b"auth_failed");
        send_task.abort();
        recv_task.abort();
        on_ready(Err(e));
        return;
    }

    match role {
        Role::Source => {
            let listener = match TcpListener::bind("127.0.0.1:0").await {
                Ok(l) => l,
                Err(e) => {
                    connection.close(0u32.into(), b"listen_failed");
                    send_task.abort();
                    recv_task.abort();
                    on_ready(Err(format!("bind local P2P forwarder failed: {e}")));
                    return;
                }
            };
            let local_port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
            on_ready(Ok(AssistP2pReady {
                local_port,
                peer: peer.to_string(),
            }));

            let conn_accept = connection.clone();
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    _ = conn_accept.closed() => break,
                    accepted = listener.accept() => {
                        let Ok((mut tcp, _)) = accepted else { break; };
                        let conn = conn_accept.clone();
                        tokio::spawn(async move {
                            let Ok((mut q_send, mut q_recv)) = conn.open_bi().await else { return; };
                            let mut q_io = tokio::io::join(q_recv, q_send);
                            let _ = tokio::io::copy_bidirectional(&mut tcp, &mut q_io).await;
                        });
                    }
                }
            }
        }
        Role::Host => {
            on_ready(Ok(AssistP2pReady {
                local_port: target_port,
                peer: peer.to_string(),
            }));
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    _ = connection.closed() => break,
                    bi = connection.accept_bi() => {
                        let Ok((q_send, q_recv)) = bi else { break; };
                        tokio::spawn(async move {
                            let Ok(mut tcp) = TcpStream::connect(("127.0.0.1", target_port)).await else {
                                return;
                            };
                            let mut q_io = tokio::io::join(q_recv, q_send);
                            let _ = tokio::io::copy_bidirectional(&mut tcp, &mut q_io).await;
                        });
                    }
                }
            }
        }
    }

    connection.close(0u32.into(), b"closed");
    let _ = tokio::time::timeout(Duration::from_millis(200), endpoint.wait_idle()).await;
    send_task.abort();
    recv_task.abort();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener as StdTcpListener;

    #[test]
    fn assist_p2p_quic_forwards_tcp_loopback() {
        let echo_listener = StdTcpListener::bind("127.0.0.1:0").expect("bind echo");
        let echo_port = echo_listener.local_addr().unwrap().port();
        thread::spawn(move || {
            if let Ok((mut s, _)) = echo_listener.accept() {
                let mut buf = [0u8; 32];
                if let Ok(n) = s.read(&mut buf) {
                    let _ = s.write_all(&buf[..n]);
                }
            }
        });

        let secret = random_secret_b64();
        let (peer_tx, peer_rx) = oneshot::channel::<PeerOffer>();
        let (src_offer_tx, src_offer_rx) = std_mpsc::channel();
        let (src_ready_tx, src_ready_rx) = std_mpsc::channel();

        let mut src_handle = start_source_session(
            secret,
            peer_rx,
            move |r| {
                let _ = src_offer_tx.send(r);
            },
            move |r| {
                let _ = src_ready_tx.send(r);
            },
        )
        .expect("start source");

        let src_offer = src_offer_rx
            .recv_timeout(Duration::from_secs(6))
            .unwrap()
            .expect("source offer");

        let (host_ready_tx, host_ready_rx) = std_mpsc::channel();
        let (host_offer, mut host_handle) = start_host_session(
            PeerOffer {
                candidates: src_offer.candidates,
                fingerprint: src_offer.fingerprint,
                secret: src_offer.secret,
            },
            echo_port,
            move |r| {
                let _ = host_ready_tx.send(r);
            },
        )
        .expect("start host");

        let _ = peer_tx.send(PeerOffer {
            candidates: host_offer.candidates,
            fingerprint: host_offer.fingerprint,
            secret: String::new(),
        });

        let src_ready = src_ready_rx
            .recv_timeout(Duration::from_secs(8))
            .unwrap()
            .expect("source ready");
        let _host_ready = host_ready_rx
            .recv_timeout(Duration::from_secs(8))
            .unwrap()
            .expect("host ready");

        let mut client =
            std::net::TcpStream::connect(("127.0.0.1", src_ready.local_port)).expect("connect fwd");
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        client.write_all(b"ping-p2p").unwrap();
        client.flush().unwrap();
        let mut resp = [0u8; 8];
        client.read_exact(&mut resp).unwrap();
        assert_eq!(&resp, b"ping-p2p");
        drop(client);

        src_handle.stop();
        host_handle.stop();
    }

    #[test]
    fn assist_p2p_cancels_promptly_during_quic_authenticate() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio rt");
        rt.block_on(async {
            let secret: [u8; 32] = rand::random();
            let host_cert = quic::generate_ephemeral_cert().expect("host cert");
            let host_fp = host_cert.fingerprint.clone();

            let host_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.expect("bind host"));
            let host_addr = host_sock.local_addr().unwrap();
            let src_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.expect("bind src"));
            let src_addr = src_sock.local_addr().unwrap();

            // Fake host: completes UDP hole-punch ACK and QUIC handshake, then stalls without calling quic::authenticate.
            let fake_host = tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let mut got_ping = false;
                while !got_ping {
                    let (n, from) = host_sock.recv_from(&mut buf).await.unwrap();
                    if parse_punch_packet(&secret, &buf[..n], Role::Source).is_some() {
                        let ack = build_punch_packet(&secret, KIND_ACK, Role::Host, 1);
                        let _ = host_sock.send_to(&ack, from).await;
                        got_ping = true;
                    }
                }
                let (to_udp_tx, mut to_udp_rx) = mpsc::channel::<Vec<u8>>(64);
                let (from_udp_tx, from_udp_rx) = mpsc::channel::<Vec<u8>>(64);
                let quic_sock = quic::Socket::new(host_addr, src_addr, to_udp_tx, from_udp_rx);
                let s_send = host_sock.clone();
                let t_send = tokio::spawn(async move {
                    while let Some(data) = to_udp_rx.recv().await {
                        let _ = s_send.send_to(&data, src_addr).await;
                    }
                });
                let s_recv = host_sock.clone();
                let t_recv = tokio::spawn(async move {
                    let mut rbuf = vec![0u8; 65536];
                    while let Ok((n, from)) = s_recv.recv_from(&mut rbuf).await {
                        if from == src_addr {
                            if n == PUNCH_FRAME_LEN && &rbuf[..8] == PUNCH_MAGIC {
                                continue;
                            }
                            if from_udp_tx.send(rbuf[..n].to_vec()).await.is_err() {
                                break;
                            }
                        }
                    }
                });
                let (_ep, conn) = quic::accept(quic_sock, host_cert, Duration::from_secs(30))
                    .await
                    .expect("host quic accept");
                // Hold the connection open until peer closes it (never calling quic::authenticate).
                let _ = tokio::time::timeout(Duration::from_secs(5), conn.closed()).await;
                t_send.abort();
                t_recv.abort();
            });

            let (stop_tx, stop_rx) = oneshot::channel();
            let cancelled = Arc::new(AtomicBool::new(false));
            let cancel_worker = cancelled.clone();
            let (ready_tx, ready_rx) = oneshot::channel();

            let src_task = tokio::spawn(run_p2p_session(
                Role::Source,
                src_sock,
                secret,
                vec![host_addr.to_string()],
                host_fp,
                None,
                0,
                cancel_worker,
                stop_rx,
                move |res| {
                    let _ = ready_tx.send(res);
                },
            ));

            // Allow UDP punch + QUIC handshake to complete so source enters quic::authenticate.
            tokio::time::sleep(Duration::from_millis(400)).await;
            let cancel_at = Instant::now();
            cancelled.store(true, Ordering::Release);
            let _ = stop_tx.send(());

            let ready = tokio::time::timeout(Duration::from_secs(3), ready_rx)
                .await
                .expect("cancel must not wait for 30s QUIC idle timeout")
                .expect("ready channel");
            let elapsed = cancel_at.elapsed();
            assert_eq!(ready.unwrap_err(), "cancelled");
            assert!(
                elapsed < Duration::from_secs(2),
                "expected prompt cancellation, took {elapsed:?}"
            );

            let _ = tokio::time::timeout(Duration::from_secs(2), src_task).await;
            let _ = tokio::time::timeout(Duration::from_secs(2), fake_host).await;
        });
    }
}
