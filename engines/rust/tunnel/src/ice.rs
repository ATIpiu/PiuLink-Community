use crate::{Role, SocketBinder};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{
    collections::HashSet,
    io,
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
    let mut muxed_mode = false;
    let mut iface_only: Option<String> = None;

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
        #[cfg(windows)]
        disable_udp_connreset(&std_sock);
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
        muxed_mode = true;
        iface_only = Some(iface.to_owned());

        let mux = UDPMuxDefault::new(UDPMuxParams::new(ResilientUdpSocket(tokio_sock)));
        udp_mux_holder = Some(mux.clone());
        UDPNetwork::Muxed(mux)
    } else {
        #[cfg(windows)]
        if !allow_loopback_test {
            let setup = setup_windows_physical_mux(stun_host.as_deref()).await?;
            custom_net = Some(setup.net);
            bound_srflx = setup.bound_srflx;
            iface_only = Some(setup.iface_name);
            muxed_mode = true;
            let mux = UDPMuxDefault::new(UDPMuxParams::new(ResilientUdpSocket(setup.sock)));
            udp_mux_holder = Some(mux.clone());
            UDPNetwork::Muxed(mux)
        } else {
            UDPNetwork::default()
        }
        #[cfg(not(windows))]
        {
            UDPNetwork::default()
        }
    };

    let urls = if muxed_mode {
        Vec::new()
    } else if let Some(ref host) = stun_host {
        vec![Url::parse_url(&format!("stun:{host}:3478"))
            .map_err(|e| format!("invalid STUN URI: {e}"))?]
    } else {
        Vec::new()
    };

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

    let network_types = if muxed_mode {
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
            "mihomo",
            "sing-box",
            "singbox",
            "wintun",
            "wireguard",
            "zerotier",
            "vethernet",
            "veth",
            "vmware",
            "virtualbox",
            "vbox",
            "docker",
            "lo",
            "wg",
            "dummy",
            "ipsec",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

struct ResilientUdpSocket(tokio::net::UdpSocket);

fn is_transient_udp_recv_error(err: &io::Error) -> bool {
    if matches!(
        err.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::Interrupted
            | io::ErrorKind::WouldBlock
    ) {
        return true;
    }
    #[cfg(windows)]
    if matches!(err.raw_os_error(), Some(10054 | 10040 | 10051 | 10065)) {
        return true;
    }
    false
}

#[async_trait::async_trait]
impl Conn for ResilientUdpSocket {
    async fn connect(&self, addr: SocketAddr) -> webrtc_util::Result<()> {
        Ok(self.0.connect(addr).await?)
    }

    async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
        loop {
            match self.0.recv(buf).await {
                Ok(n) => return Ok(n),
                Err(err) if is_transient_udp_recv_error(&err) => continue,
                Err(err) => return Err(err.into()),
            }
        }
    }

    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        loop {
            match self.0.recv_from(buf).await {
                Ok(pair) => return Ok(pair),
                Err(err) if is_transient_udp_recv_error(&err) => continue,
                Err(err) => return Err(err.into()),
            }
        }
    }

    async fn send(&self, buf: &[u8]) -> webrtc_util::Result<usize> {
        Ok(self.0.send(buf).await?)
    }

    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> webrtc_util::Result<usize> {
        Ok(self.0.send_to(buf, target).await?)
    }

    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        Ok(self.0.local_addr()?)
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        None
    }

    async fn close(&self) -> webrtc_util::Result<()> {
        Ok(())
    }

    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

#[cfg(windows)]
fn disable_udp_connreset(sock: &std::net::UdpSocket) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{WSAIoctl, SIO_UDP_CONNRESET, SOCKET};

    let enable: i32 = 0;
    let mut bytes_returned: u32 = 0;
    unsafe {
        let _ = WSAIoctl(
            sock.as_raw_socket() as SOCKET,
            SIO_UDP_CONNRESET,
            (&enable as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
            std::ptr::null_mut(),
            0,
            &mut bytes_returned,
            std::ptr::null_mut(),
            None,
        );
    }
}

#[cfg(windows)]
fn windows_physical_ipv4s() -> Vec<(String, Ipv4Addr)> {
    use windows_sys::Win32::{
        Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR},
        NetworkManagement::{
            IpHelper::{
                GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
                GAA_FLAG_SKIP_MULTICAST, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL,
                IP_ADAPTER_ADDRESSES_LH,
            },
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{AF_INET, SOCKADDR_IN},
    };

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    let mut buf = vec![0u8; size as usize];

    for _ in 0..4 {
        let rc = unsafe {
            GetAdaptersAddresses(
                AF_INET as u32,
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                &mut size,
            )
        };
        if rc == NO_ERROR {
            break;
        }
        if rc == ERROR_BUFFER_OVERFLOW {
            buf.resize(size as usize, 0);
            continue;
        }
        return Vec::new();
    }

    let mut primary = Vec::new();
    let mut secondary = Vec::new();
    let mut seen = HashSet::new();
    let mut adapter = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();

    while !adapter.is_null() {
        let entry = unsafe { &*adapter };
        if entry.OperStatus == IfOperStatusUp
            && entry.IfType != IF_TYPE_SOFTWARE_LOOPBACK
            && entry.IfType != IF_TYPE_TUNNEL
        {
            let name = unsafe { decode_wide_cstr(entry.FriendlyName) };
            if !name.is_empty() && physical(&name) {
                let is_wsl = name.to_ascii_lowercase().starts_with("vethernet (wsl");
                let mut unicast = entry.FirstUnicastAddress;
                while !unicast.is_null() {
                    let u = unsafe { &*unicast };
                    let sa = u.Address.lpSockaddr;
                    if !sa.is_null()
                        && unsafe { (*sa).sa_family } == AF_INET
                        && (u.Address.iSockaddrLength as usize) >= std::mem::size_of::<SOCKADDR_IN>()
                    {
                        let sin = unsafe { &*(sa.cast::<SOCKADDR_IN>()) };
                        let ip = Ipv4Addr::from(unsafe { sin.sin_addr.S_un.S_addr }.to_ne_bytes());
                        if usable(IpAddr::V4(ip)) && seen.insert((name.clone(), ip)) {
                            if is_wsl {
                                secondary.push((name.clone(), ip));
                            } else {
                                primary.push((name.clone(), ip));
                            }
                        }
                    }
                    unicast = u.Next;
                }
            }
        }
        adapter = entry.Next;
    }

    primary.extend(secondary);
    primary
}

#[cfg(windows)]
unsafe fn decode_wide_cstr(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
}

#[cfg(windows)]
struct WindowsMuxSetup {
    iface_name: String,
    net: Arc<Net>,
    sock: tokio::net::UdpSocket,
    bound_srflx: Option<(SocketAddr, Option<IpAddr>, u16)>,
}

#[cfg(windows)]
async fn setup_windows_physical_mux(stun_host: Option<&str>) -> Result<WindowsMuxSetup, String> {
    let phys = windows_physical_ipv4s();
    let stun_server = if let Some(host) = stun_host {
        resolve_stun_ipv4(host, 3478).await
    } else {
        None
    };

    let mut chosen: Option<(String, Ipv4Addr, tokio::net::UdpSocket, Option<SocketAddr>)> = None;

    if let Some(server) = stun_server {
        if !phys.is_empty() {
            let total = phys.len();
            let (tx, mut rx) = mpsc::channel(total);
            for (idx, (iface_name, ip)) in phys.iter().cloned().enumerate() {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let Ok(std_sock) = std::net::UdpSocket::bind(SocketAddr::from((ip, 0))) else {
                        let _ = tx.send((idx, None)).await;
                        return;
                    };
                    disable_udp_connreset(&std_sock);
                    if std_sock.set_nonblocking(true).is_err() {
                        let _ = tx.send((idx, None)).await;
                        return;
                    }
                    let Ok(tokio_sock) = tokio::net::UdpSocket::from_std(std_sock) else {
                        let _ = tx.send((idx, None)).await;
                        return;
                    };
                    let srflx =
                        probe_stun_ipv4_with_delays(&tokio_sock, server, &[150, 250, 400]).await;
                    let res = srflx.map(|mapped| (iface_name, ip, tokio_sock, mapped));
                    let _ = tx.send((idx, res)).await;
                });
            }
            drop(tx);

            let mut best: Option<(usize, String, Ipv4Addr, tokio::net::UdpSocket, SocketAddr)> =
                None;
            while let Some((idx, outcome)) = rx.recv().await {
                if let Some((iface_name, ip, tokio_sock, mapped)) = outcome {
                    if idx == 0 {
                        chosen = Some((iface_name, ip, tokio_sock, Some(mapped)));
                        break;
                    }
                    if best.as_ref().is_none_or(|(best_idx, ..)| idx < *best_idx) {
                        best = Some((idx, iface_name, ip, tokio_sock, mapped));
                    }
                }
            }
            if chosen.is_none() {
                if let Some((_, iface_name, ip, tokio_sock, mapped)) = best {
                    chosen = Some((iface_name, ip, tokio_sock, Some(mapped)));
                }
            }
        }
    }

    if chosen.is_none() {
        if let Some((iface_name, ip)) = phys.first().cloned() {
            let std_sock = std::net::UdpSocket::bind(SocketAddr::from((ip, 0)))
                .map_err(|e| format!("bind physical UDP socket: {e}"))?;
            disable_udp_connreset(&std_sock);
            std_sock
                .set_nonblocking(true)
                .map_err(|e| format!("set nonblocking UDP socket: {e}"))?;
            let tokio_sock = tokio::net::UdpSocket::from_std(std_sock)
                .map_err(|e| format!("wrap tokio UDP socket: {e}"))?;
            chosen = Some((iface_name, ip, tokio_sock, None));
        } else {
            let std_sock = std::net::UdpSocket::bind("0.0.0.0:0")
                .map_err(|e| format!("bind fallback UDP socket: {e}"))?;
            disable_udp_connreset(&std_sock);
            std_sock
                .set_nonblocking(true)
                .map_err(|e| format!("set nonblocking UDP socket: {e}"))?;
            let tokio_sock = tokio::net::UdpSocket::from_std(std_sock)
                .map_err(|e| format!("wrap tokio UDP socket: {e}"))?;
            let srflx = if let Some(server) = stun_server {
                probe_stun_ipv4_with_delays(&tokio_sock, server, &[150, 250, 400]).await
            } else {
                None
            };
            let local_ip = stun_server
                .and_then(probe_default_local_ipv4)
                .or_else(|| {
                    srflx.and_then(|addr| match addr.ip() {
                        IpAddr::V4(ip) if usable(IpAddr::V4(ip)) => Some(ip),
                        _ => None,
                    })
                })
                .ok_or_else(|| "no direct UDP candidates on physical interfaces".to_string())?;
            chosen = Some(("default".to_owned(), local_ip, tokio_sock, srflx));
        }
    }

    let (iface_name, local_ip, sock, srflx) = chosen.expect("chosen socket must exist");
    let local_port = sock.local_addr().map(|a| a.port()).unwrap_or(0);
    let net = single_ipv4_net(&iface_name, local_ip);
    let bound_srflx = srflx.map(|mapped| (mapped, Some(IpAddr::V4(local_ip)), local_port));
    Ok(WindowsMuxSetup {
        iface_name,
        net,
        sock,
        bound_srflx,
    })
}

#[cfg(windows)]
fn probe_default_local_ipv4(target: SocketAddr) -> Option<Ipv4Addr> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect(target).ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if usable(IpAddr::V4(ip)) => Some(ip),
        _ => None,
    }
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

fn single_ipv4_net(iface: &str, ip: Ipv4Addr) -> Arc<Net> {
    let mut ifs = Vec::new();
    if let Ok(ipnet) = Interface::convert(
        SocketAddr::new(IpAddr::V4(ip), 0),
        Some(SocketAddr::new(Ipv4Addr::new(255, 255, 255, 255).into(), 0)),
    ) {
        ifs.push(Interface::new(iface.to_owned(), vec![ipnet]));
    }
    Arc::new(Net::Ifs(ifs))
}

fn ensure_bound_interface_net(iface: &str, preferred_ip: Option<IpAddr>) -> Arc<Net> {
    let preferred_v4 = match preferred_ip {
        Some(IpAddr::V4(ip)) if usable(IpAddr::V4(ip)) => Some(ip),
        _ => None,
    };
    if let Net::Ifs(ifs) = Net::new(None) {
        if let Some(entry) = ifs.iter().find(|entry| entry.name() == iface) {
            let entry_v4s: Vec<Ipv4Addr> = entry
                .addrs()
                .iter()
                .filter_map(|net_addr| match net_addr.addr() {
                    IpAddr::V4(ip) if usable(IpAddr::V4(ip)) => Some(ip),
                    _ => None,
                })
                .collect();
            if let Some(chosen) = preferred_v4
                .filter(|ip| entry_v4s.contains(ip))
                .or_else(|| entry_v4s.first().copied())
            {
                return single_ipv4_net(iface, chosen);
            }
        }
    }
    if let Some(ip) = preferred_v4 {
        return single_ipv4_net(iface, ip);
    }
    Arc::new(Net::Ifs(Vec::new()))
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
    probe_stun_ipv4_with_delays(sock, server, &[150, 250, 400, 500]).await
}

async fn probe_stun_ipv4_with_delays(
    sock: &tokio::net::UdpSocket,
    server: SocketAddr,
    delays_ms: &[u64],
) -> Option<SocketAddr> {
    let mut txid = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut txid);
    let mut req = [0u8; 20];
    req[0..2].copy_from_slice(&0x0001u16.to_be_bytes());
    req[2..4].copy_from_slice(&0u16.to_be_bytes());
    req[4..8].copy_from_slice(&0x2112_a442u32.to_be_bytes());
    req[8..20].copy_from_slice(&txid);

    let mut buf = [0u8; 512];
    for &wait_ms in delays_ms {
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
                Ok(Err(ref err)) if is_transient_udp_recv_error(err) => continue,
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

    #[tokio::test]
    async fn resilient_udp_survives_icmp_port_unreachable() {
        let dead = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let dead_addr = dead.local_addr().unwrap();
        drop(dead);

        let std_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        std_sock.set_nonblocking(true).unwrap();
        #[cfg(windows)]
        disable_udp_connreset(&std_sock);
        let sock = ResilientUdpSocket(tokio::net::UdpSocket::from_std(std_sock).unwrap());
        let local_addr = sock.local_addr().unwrap();

        let _ = sock.send_to(b"probe-closed", dead_addr).await;

        let peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let peer_addr = peer.local_addr().unwrap();
        peer.send_to(b"ok-after-icmp", local_addr).await.unwrap();

        let mut buf = [0u8; 64];
        let (n, src) = tokio::time::timeout(Duration::from_secs(2), sock.recv_from(&mut buf))
            .await
            .expect("recv timed out")
            .expect("recv failed after ICMP");
        assert_eq!(&buf[..n], b"ok-after-icmp");
        assert_eq!(src, peer_addr);
    }

    #[cfg(windows)]
    #[test]
    fn windows_physical_ipv4s_excludes_virtual_adapters() {
        let entries = windows_physical_ipv4s();
        for (name, ip) in entries {
            assert!(physical(&name), "unexpected virtual adapter: {name}");
            assert!(usable(IpAddr::V4(ip)), "unexpected unusable IP: {ip}");
            let lower = name.to_ascii_lowercase();
            assert!(!lower.starts_with("meta"), "Meta adapter leaked: {name}");
            assert!(
                !lower.starts_with("tailscale"),
                "Tailscale adapter leaked: {name}"
            );
            assert!(
                !lower.starts_with("vethernet (default"),
                "Default Switch leaked: {name}"
            );
            assert_ne!(ip.octets()[0..2], [198, 18], "BENCHMARK/TUN IP leaked: {ip}");
        }
    }
}
