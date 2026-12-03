use crate::{Role, SocketBinder};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
use webrtc_ice::{
    agent::{agent_config::AgentConfig, Agent},
    candidate::{
        candidate_base::{unmarshal_candidate, CandidateBaseConfig},
        candidate_server_reflexive::CandidateServerReflexiveConfig,
        Candidate, CandidateType,
    },
    mdns::MulticastDnsMode,
    network_type::NetworkType,
    udp_mux::{UDPMuxDefault, UDPMuxParams},
    udp_network::UDPNetwork,
    url::Url,
};
use webrtc_util::{
    vnet::{interface::Interface, net::Net},
    Conn,
};
use zeroize::Zeroize;

const MAX_CANDIDATES: usize = 24;
const MAX_SIGNAL_BODY: u64 = 8192;
pub const DEFAULT_SERVICE: &str = "https://atipiu.org:8443/piulink/";

#[derive(Serialize, Deserialize)]
struct Description {
    user: String,
    password: String,
    candidates: Vec<String>,
    fingerprint: String,
    proof: String,
}

impl Drop for Description {
    fn drop(&mut self) {
        self.password.zeroize();
        self.proof.zeroize();
    }
}

impl Description {
    fn tag(&self, key: &[u8], id: &str, role: &str) -> Vec<u8> {
        let mut body = serde_json::to_vec(&DescriptionBody {
            user: &self.user,
            password: &self.password,
            candidates: &self.candidates,
            fingerprint: &self.fingerprint,
            proof: "",
        })
        .expect("serialized description has only strings and arrays");
        let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap();
        mac.update(b"piulink-ice-v2|");
        mac.update(id.as_bytes());
        mac.update(b"|");
        mac.update(role.as_bytes());
        mac.update(b"|");
        mac.update(&body);
        body.zeroize();
        mac.finalize().into_bytes().to_vec()
    }

    fn validate(&self, key: &[u8], id: &str, peer_role: Role, allow_loopback: bool) -> bool {
        use subtle::ConstantTimeEq;
        let plain_ascii = |s: &str| {
            s.bytes()
                .all(|c| c.is_ascii_graphic() && !matches!(c, b'<' | b'>' | b'&' | b'"' | b'\\'))
        };
        let fp_ok = match peer_role {
            Role::Host => {
                self.fingerprint.len() == 64
                    && self
                        .fingerprint
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            }
            Role::Source => self.fingerprint.is_empty(),
        };
        let min_ufrag = if allow_loopback { 1 } else { 4 };
        let min_pwd = if allow_loopback { 4 } else { 22 };
        if !(min_ufrag..=128).contains(&self.user.len())
            || !(min_pwd..=128).contains(&self.password.len())
            || !plain_ascii(&self.user)
            || !plain_ascii(&self.password)
            || !(1..=MAX_CANDIDATES).contains(&self.candidates.len())
            || self
                .candidates
                .iter()
                .any(|line| line.len() > 240 || !line.split(' ').all(plain_ascii))
            || !fp_ok
        {
            return false;
        }
        let expected = self.tag(key, id, peer_role.as_str());
        URL_SAFE_NO_PAD
            .decode(&self.proof)
            .ok()
            .is_some_and(|actual| bool::from(actual.ct_eq(&expected)))
    }
}

#[derive(Serialize)]
struct DescriptionBody<'a> {
    user: &'a str,
    password: &'a str,
    candidates: &'a [String],
    fingerprint: &'a str,
    proof: &'a str,
}

#[derive(Serialize)]
struct Exchange<'a> {
    id: &'a str,
    info: &'a Description,
}

pub struct Path {
    pub agent: Agent,
    pub connection: Arc<dyn Conn + Send + Sync>,
    pub local: SocketAddr,
    pub peer: SocketAddr,
    pub fingerprint: String,
    pub _udp_mux: Option<Arc<UDPMuxDefault>>,
}

pub async fn rendezvous(
    base: &str,
    id: &str,
    ticket: &str,
    key: &[u8; 32],
    role: Role,
    host_fingerprint: Option<&str>,
    bound: Option<(&str, &SocketBinder)>,
    allow_loopback_test: bool,
    stopping: Arc<AtomicBool>,
) -> Result<Path, String> {
    let stun_host = if allow_loopback_test {
        None
    } else if base == DEFAULT_SERVICE {
        Some("172.245.182.117".to_owned())
    } else {
        Some(
            ureq::http::Uri::try_from(base)
                .ok()
                .and_then(|uri| uri.host().map(str::to_owned))
                .ok_or_else(|| "invalid service base URI".to_string())?,
        )
    };

    let mut udp_mux_holder = None;
    let mut custom_net = None;
    let mut bound_srflx = None;
    let udp_network = if let Some((iface, binder)) = bound {
        let std_sock = std::net::UdpSocket::bind("0.0.0.0:0")
            .map_err(|e| format!("bind direct UDP socket: {e}"))?;
        std_sock
            .set_nonblocking(true)
            .map_err(|e| format!("set nonblocking UDP socket: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            binder(std_sock.as_raw_fd()).map_err(|e| format!("bind socket to bearer: {e}"))?;
        }
        #[cfg(not(unix))]
        {
            let _ = binder;
        }
        let tokio_sock = tokio::net::UdpSocket::from_std(std_sock)
            .map_err(|e| format!("wrap tokio UDP socket: {e}"))?;
        let local_port = tokio_sock.local_addr().map(|a| a.port()).unwrap_or(0);
        let stun_server = if let Some(ref host) = stun_host {
            resolve_stun_ipv4(host, 3478).await
        } else {
            None
        };
        let srflx = if let Some(server) = stun_server {
            probe_stun_ipv4(&tokio_sock, server).await
        } else {
            None
        };
        let local_v4 = stun_server
            .and_then(|server| probe_bound_local_ipv4(binder, server))
            .or_else(|| srflx.map(|addr| addr.ip()));
        custom_net = Some(ensure_bound_interface_net(iface, local_v4));
        bound_srflx = srflx.map(|addr| (addr, local_v4, local_port));

        let mux = UDPMuxDefault::new(UDPMuxParams::new(tokio_sock));
        udp_mux_holder = Some(mux.clone());
        UDPNetwork::Muxed(mux)
    } else {
        UDPNetwork::default()
    };

    let urls = if bound.is_some() {
        Vec::new()
    } else if let Some(ref host) = stun_host {
        vec![Url::parse_url(&format!("stun:{host}:3478"))
            .map_err(|e| format!("invalid STUN URI: {e}"))?]
    } else {
        Vec::new()
    };

    let iface_only = bound.map(|(iface, _)| iface.to_owned());
    let interface_filter: Arc<Option<Box<dyn Fn(&str) -> bool + Send + Sync>>> =
        if allow_loopback_test {
            Arc::new(None)
        } else if let Some(expected_iface) = iface_only {
            Arc::new(Some(Box::new(move |name: &str| {
                name == expected_iface && physical(name)
            })))
        } else {
            Arc::new(Some(Box::new(physical)))
        };

    let ip_filter: Arc<Option<Box<dyn Fn(IpAddr) -> bool + Send + Sync>>> = if allow_loopback_test {
        Arc::new(Some(Box::new(|ip: IpAddr| ip.is_loopback())))
    } else {
        Arc::new(Some(Box::new(usable)))
    };

    let network_types = if bound.is_some() {
        vec![NetworkType::Udp4]
    } else {
        vec![NetworkType::Udp4, NetworkType::Udp6]
    };

    let agent = Agent::new(AgentConfig {
        urls,
        network_types,
        candidate_types: vec![CandidateType::Host, CandidateType::ServerReflexive],
        interface_filter,
        ip_filter,
        udp_network,
        net: custom_net,
        include_loopback: allow_loopback_test,
        multicast_dns_mode: MulticastDnsMode::Disabled,
        check_interval: Duration::from_millis(100),
        host_acceptance_min_wait: Some(Duration::ZERO),
        srflx_acceptance_min_wait: Some(Duration::from_millis(150)),
        prflx_acceptance_min_wait: Some(Duration::from_millis(300)),
        ..Default::default()
    })
    .await
    .map_err(|e| format!("create ICE agent: {e}"))?;

    let (complete, gathered) = oneshot::channel();
    let mut complete = Some(complete);
    agent.on_candidate(Box::new(move |candidate| {
        if candidate.is_none() {
            if let Some(complete) = complete.take() {
                let _ = complete.send(());
            }
        }
        Box::pin(async {})
    }));

    let outcome = exchange_and_connect(
        &agent,
        base,
        id,
        ticket,
        key,
        role,
        host_fingerprint,
        bound.is_some(),
        bound_srflx,
        allow_loopback_test,
        stopping,
        gathered,
    )
    .await;

    match outcome {
        Ok((connection, local, peer, fingerprint)) => Ok(Path {
            agent,
            connection,
            local,
            peer,
            fingerprint,
            _udp_mux: udp_mux_holder,
        }),
        Err(err) => {
            if let Some(mux) = udp_mux_holder {
                let _ = webrtc_ice::udp_mux::UDPMux::close(mux.as_ref()).await;
            }
            let _ = agent.close().await;
            Err(err)
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn exchange_and_connect(
    agent: &Agent,
    base: &str,
    id: &str,
    ticket: &str,
    key: &[u8; 32],
    role: Role,
    host_fingerprint: Option<&str>,
    bound_bearer: bool,
    bound_srflx: Option<(SocketAddr, Option<IpAddr>, u16)>,
    allow_loopback: bool,
    stopping: Arc<AtomicBool>,
    gathered: oneshot::Receiver<()>,
) -> Result<(Arc<dyn Conn + Send + Sync>, SocketAddr, SocketAddr, String), String> {
    agent
        .gather_candidates()
        .map_err(|e| format!("gather ICE candidates: {e}"))?;
    let _ = tokio::time::timeout(Duration::from_millis(2200), gathered).await;
    let (user, password) = agent.get_local_user_credentials().await;
    let local_cands = agent
        .get_local_candidates()
        .await
        .map_err(|e| format!("read ICE candidates: {e}"))?;
    let mut candidates = selected_candidates(local_cands, allow_loopback);
    if let Some((srflx, rel_ip, rel_port)) = bound_srflx {
        if usable(srflx.ip()) {
            if let Some(line) = marshal_srflx_candidate(srflx, rel_ip, rel_port) {
                if !candidates.iter().any(|c| c == &line) {
                    if candidates.len() >= MAX_CANDIDATES {
                        candidates.pop();
                    }
                    candidates.insert(0, line);
                }
            }
        }
    }
    if candidates.is_empty() {
        return Err("no direct UDP candidates on physical interfaces".into());
    }
    let own_fp = host_fingerprint.unwrap_or("").to_owned();
    let mut description = Description {
        user,
        password,
        candidates,
        fingerprint: own_fp.clone(),
        proof: String::new(),
    };
    description.proof = URL_SAFE_NO_PAD.encode(description.tag(key, id, role.as_str()));
    let local_count = description.candidates.len();
    let remote = exchange(base, id, ticket, description, stopping).await?;
    let peer_role = match role {
        Role::Source => Role::Host,
        Role::Host => Role::Source,
    };
    if !remote.validate(key, id, peer_role, allow_loopback) {
        return Err("peer description authentication failed".into());
    }
    let mut good = 0usize;
    for line in &remote.candidates {
        if let Ok(candidate) = unmarshal_candidate(line) {
            if eligible(&candidate, allow_loopback) {
                let candidate: Arc<dyn Candidate + Send + Sync> = Arc::new(candidate);
                agent
                    .add_remote_candidate(&candidate)
                    .map_err(|e| format!("add remote candidate: {e}"))?;
                good += 1;
            }
        }
    }
    if good == 0 {
        return Err("no usable remote UDP candidates".into());
    }
    let (_stop, cancel) = mpsc::channel::<()>(1);
    let check_timeout = if bound_bearer {
        Duration::from_secs(9)
    } else {
        Duration::from_secs(18)
    };
    let connect_fut = async {
        match role {
            Role::Source => agent
                .dial(cancel, remote.user.clone(), remote.password.clone())
                .await
                .map(|c| c as Arc<dyn Conn + Send + Sync>),
            Role::Host => agent
                .accept(cancel, remote.user.clone(), remote.password.clone())
                .await
                .map(|c| c as Arc<dyn Conn + Send + Sync>),
        }
    };
    let connection = tokio::time::timeout(check_timeout, connect_fut)
        .await
        .map_err(|_| format!("direct ICE checks timed out ({local_count} local, {good} remote)"))?
        .map_err(|e| format!("direct ICE checks failed ({local_count} local, {good} remote): {e}"))?;
    let local = connection
        .local_addr()
        .map_err(|e| format!("missing local ICE addr: {e}"))?;
    let peer = connection
        .remote_addr()
        .ok_or_else(|| "missing selected UDP pair".to_string())?;
    let fp = match role {
        Role::Source => remote.fingerprint.clone(),
        Role::Host => own_fp,
    };
    Ok((connection, local, peer, fp))
}

async fn exchange(
    base: &str,
    id: &str,
    ticket: &str,
    info: Description,
    stopping: Arc<AtomicBool>,
) -> Result<Description, String> {
    let endpoint = format!("{base}v2/exchange");
    let ticket = zeroize::Zeroizing::new(format!("Bearer {ticket}"));
    let mut header = ureq::http::HeaderValue::from_str(&ticket)
        .map_err(|_| "invalid signaling ticket".to_string())?;
    header.set_sensitive(true);
    let payload = zeroize::Zeroizing::new(
        serde_json::to_vec(&Exchange { id, info: &info }).map_err(|e| e.to_string())?,
    );
    tokio::task::spawn_blocking(move || {
        let client: ureq::Agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        while !stopping.load(Ordering::Acquire) {
            let res = client
                .post(&endpoint)
                .content_type("application/json")
                .header("Authorization", header.clone())
                .send(payload.as_slice());
            match res {
                Ok(res) if res.status() == 200 => {
                    return res
                        .into_body()
                        .into_with_config()
                        .limit(MAX_SIGNAL_BODY)
                        .read_json()
                        .map_err(|e| format!("invalid signaling response: {e}"));
                }
                Ok(res) if res.status() == 204 => {}
                Err(ureq::Error::StatusCode(502 | 503 | 504)) => {}
                Err(ureq::Error::Timeout(_) | ureq::Error::Io(_)) => {}
                Ok(res) => return Err(format!("ICE signaling HTTP {}", res.status())),
                Err(e) => return Err(format!("ICE signaling unavailable: {e}")),
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        Err("ICE signaling cancelled".into())
    })
    .await
    .map_err(|e| format!("ICE signaling join: {e}"))?
}

fn selected_candidates(
    candidates: Vec<Arc<dyn Candidate + Send + Sync>>,
    allow_loopback: bool,
) -> Vec<String> {
    let mut eligible_list: Vec<_> = candidates
        .into_iter()
        .filter(|candidate| eligible(candidate.as_ref(), allow_loopback))
        .collect();
    if eligible_list.len() <= MAX_CANDIDATES {
        return eligible_list.iter().map(|c| c.marshal()).collect();
    }
    eligible_list.sort_by_key(|candidate| std::cmp::Reverse(candidate.priority()));
    let mut groups = HashSet::new();
    let (diverse, others): (Vec<_>, Vec<_>) = eligible_list.into_iter().partition(|candidate| {
        let address = candidate.addr().ip();
        groups.insert((
            candidate.network_type().to_string(),
            candidate.candidate_type().to_string(),
            match address {
                IpAddr::V4(ip) => ip.is_private(),
                IpAddr::V6(ip) => ip.is_unique_local(),
            },
        ))
    });
    diverse
        .iter()
        .chain(&others)
        .take(MAX_CANDIDATES)
        .map(|candidate| candidate.marshal())
        .collect()
}

fn eligible(candidate: &dyn Candidate, allow_loopback: bool) -> bool {
    matches!(
        candidate.network_type(),
        NetworkType::Udp4 | NetworkType::Udp6
    ) && matches!(
        candidate.candidate_type(),
        CandidateType::Host | CandidateType::ServerReflexive
    ) && (if allow_loopback {
        candidate.addr().ip().is_loopback()
    } else {
        usable(candidate.addr().ip())
    })
}

fn physical(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("vethernet (wsl")
        || ![
            "tailscale",
            "tun",
            "utun",
            "meta",
            "clash",
            "vethernet",
            "veth",
            "docker",
            "lo",
            "wg",
            "dummy",
            "ipsec",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

fn usable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            (1..224).contains(&a)
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !(a == 198 && matches!(b, 18 | 19))
        }
        IpAddr::V6(ip) => ip.octets()[0] >> 5 == 1 || ip.is_unique_local(),
    }
}

async fn resolve_stun_ipv4(host: &str, port: u16) -> Option<SocketAddr> {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Some(SocketAddr::new(IpAddr::V4(ip), port));
    }
    tokio::net::lookup_host((host, port))
        .await
        .ok()?
        .find(|addr| addr.is_ipv4())
}

fn probe_bound_local_ipv4(binder: &SocketBinder, target: SocketAddr) -> Option<IpAddr> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        binder(sock.as_raw_fd()).ok()?;
    }
    #[cfg(not(unix))]
    {
        let _ = binder;
    }
    sock.connect(target).ok()?;
    let ip = sock.local_addr().ok()?.ip();
    if ip.is_ipv4() && usable(ip) {
        Some(ip)
    } else {
        None
    }
}

fn ensure_bound_interface_net(iface: &str, fallback_ip: Option<IpAddr>) -> Arc<Net> {
    let mut net = Net::new(None);
    if let Net::Ifs(ref mut ifs) = net {
        let has_usable_v4 = ifs.iter().any(|entry| {
            entry.name() == iface
                && entry
                    .addrs()
                    .iter()
                    .any(|net_addr| net_addr.addr().is_ipv4() && usable(net_addr.addr()))
        });
        if !has_usable_v4 {
            if let Some(ip) = fallback_ip.filter(|ip| ip.is_ipv4() && usable(*ip)) {
                if let Ok(ipnet) = Interface::convert(
                    SocketAddr::new(ip, 0),
                    Some(SocketAddr::new(Ipv4Addr::new(255, 255, 255, 255).into(), 0)),
                ) {
                    if let Some(existing) = ifs.iter_mut().find(|entry| entry.name() == iface) {
                        existing.add_addr(ipnet);
                    } else {
                        ifs.push(Interface::new(iface.to_owned(), vec![ipnet]));
                    }
                }
            }
        }
    }
    Arc::new(net)
}

fn marshal_srflx_candidate(
    srflx: SocketAddr,
    rel_ip: Option<IpAddr>,
    rel_port: u16,
) -> Option<String> {
    let rel = rel_ip
        .filter(|ip| ip.is_ipv4())
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let config = CandidateServerReflexiveConfig {
        base_config: CandidateBaseConfig {
            network: "udp".into(),
            address: srflx.ip().to_string(),
            port: srflx.port(),
            component: 1,
            ..Default::default()
        },
        rel_addr: rel.to_string(),
        rel_port,
    };
    config
        .new_candidate_server_reflexive()
        .ok()
        .map(|candidate| candidate.marshal())
}

async fn probe_stun_ipv4(sock: &tokio::net::UdpSocket, server: SocketAddr) -> Option<SocketAddr> {
    let mut txid = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut txid);
    let mut req = [0u8; 20];
    req[0..2].copy_from_slice(&0x0001u16.to_be_bytes());
    req[2..4].copy_from_slice(&0u16.to_be_bytes());
    req[4..8].copy_from_slice(&0x2112_a442u32.to_be_bytes());
    req[8..20].copy_from_slice(&txid);

    let mut buf = [0u8; 512];
    for wait_ms in [150u64, 250, 400, 500] {
        if sock.send_to(&req, server).await.is_err() {
            return None;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, sock.recv_from(&mut buf)).await {
                Ok(Ok((n, _src))) => {
                    if let Some(mapped) = parse_stun_binding_response(&buf[..n], &txid) {
                        return Some(mapped);
                    }
                }
                Ok(Err(_)) | Err(_) => break,
            }
        }
    }
    None
}

fn parse_stun_binding_response(packet: &[u8], txid: &[u8; 12]) -> Option<SocketAddr> {
    if packet.len() < 20
        || packet[0..2] != [0x01, 0x01]
        || packet[4..8] != [0x21, 0x12, 0xa4, 0x42]
        || packet[8..20] != txid[..]
    {
        return None;
    }
    let msg_len = u16::from_be_bytes([packet[2], packet[3]]) as usize;
    let end = 20usize.checked_add(msg_len)?.min(packet.len());
    let mut mapped_fallback = None;
    let mut pos = 20usize;
    while pos + 4 <= end {
        let attr_type = u16::from_be_bytes([packet[pos], packet[pos + 1]]);
        let attr_len = u16::from_be_bytes([packet[pos + 2], packet[pos + 3]]) as usize;
        let val_start = pos + 4;
        let Some(val_end) = val_start.checked_add(attr_len) else {
            break;
        };
        if val_end > end {
            break;
        }
        let val = &packet[val_start..val_end];
        if attr_type == 0x0020 && val.len() >= 8 && val[1] == 0x01 {
            let port = u16::from_be_bytes([val[2], val[3]]) ^ 0x2112;
            let ip = Ipv4Addr::new(
                val[4] ^ 0x21,
                val[5] ^ 0x12,
                val[6] ^ 0xa4,
                val[7] ^ 0x42,
            );
            return Some(SocketAddr::new(IpAddr::V4(ip), port));
        }
        if attr_type == 0x0001 && val.len() >= 8 && val[1] == 0x01 && mapped_fallback.is_none() {
            let port = u16::from_be_bytes([val[2], val[3]]);
            let ip = Ipv4Addr::new(val[4], val[5], val[6], val[7]);
            mapped_fallback = Some(SocketAddr::new(IpAddr::V4(ip), port));
        }
        pos = val_start + ((attr_len + 3) & !3);
    }
    mapped_fallback
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stun_probe_parses_xor_mapped_and_mapped_ipv4() {
        let server = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server.local_addr().unwrap();
        let client = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();

        let srv = tokio::spawn(async move {
            let mut req = [0u8; 64];
            let (n, peer) = server.recv_from(&mut req).await.unwrap();
            assert_eq!(n, 20);
            let mut resp = [0u8; 32];
            resp[0..2].copy_from_slice(&0x0101u16.to_be_bytes());
            resp[2..4].copy_from_slice(&12u16.to_be_bytes());
            resp[4..8].copy_from_slice(&0x2112_a442u32.to_be_bytes());
            resp[8..20].copy_from_slice(&req[8..20]);
            // XOR-MAPPED-ADDRESS for 203.0.113.45:54321
            resp[20..22].copy_from_slice(&0x0020u16.to_be_bytes());
            resp[22..24].copy_from_slice(&8u16.to_be_bytes());
            resp[24] = 0;
            resp[25] = 0x01;
            resp[26..28].copy_from_slice(&(54321u16 ^ 0x2112).to_be_bytes());
            resp[28..32].copy_from_slice(&[203 ^ 0x21, 0 ^ 0x12, 113 ^ 0xa4, 45 ^ 0x42]);
            server.send_to(&resp, peer).await.unwrap();
        });

        let mapped = probe_stun_ipv4(&client, server_addr).await;
        srv.await.unwrap();
        assert_eq!(
            mapped,
            Some(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::new(203, 0, 113, 45)),
                54321
            ))
        );

        let txid = [7u8; 12];
        let mut mapped_resp = [0u8; 32];
        mapped_resp[0..2].copy_from_slice(&0x0101u16.to_be_bytes());
        mapped_resp[2..4].copy_from_slice(&12u16.to_be_bytes());
        mapped_resp[4..8].copy_from_slice(&0x2112_a442u32.to_be_bytes());
        mapped_resp[8..20].copy_from_slice(&txid);
        mapped_resp[20..22].copy_from_slice(&0x0001u16.to_be_bytes());
        mapped_resp[22..24].copy_from_slice(&8u16.to_be_bytes());
        mapped_resp[24] = 0;
        mapped_resp[25] = 0x01;
        mapped_resp[26..28].copy_from_slice(&40001u16.to_be_bytes());
        mapped_resp[28..32].copy_from_slice(&[198, 51, 100, 9]);
        assert_eq!(
            parse_stun_binding_response(&mapped_resp, &txid),
            Some(SocketAddr::new(
                IpAddr::V4(Ipv4Addr::new(198, 51, 100, 9)),
                40001
            ))
        );
    }

    #[test]
    fn bound_srflx_candidate_marshals_and_roundtrips() {
        let srflx = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 45)), 54321);
        let line = marshal_srflx_candidate(
            srflx,
            Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20))),
            43210,
        )
        .expect("marshal srflx");
        let parsed = unmarshal_candidate(&line).expect("unmarshal srflx");
        assert_eq!(parsed.candidate_type(), CandidateType::ServerReflexive);
        assert_eq!(parsed.address(), "203.0.113.45");
        assert_eq!(parsed.port(), 54321);
        assert!(eligible(&parsed, false));
    }
}
