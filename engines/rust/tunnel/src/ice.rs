use crate::{Role, SocketBinder};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{
    collections::HashSet,
    net::{IpAddr, SocketAddr},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
use webrtc_ice::{
    agent::{agent_config::AgentConfig, Agent},
    candidate::{candidate_base::unmarshal_candidate, Candidate, CandidateType},
    mdns::MulticastDnsMode,
    network_type::NetworkType,
    udp_mux::{UDPMuxDefault, UDPMuxParams},
    udp_network::UDPNetwork,
    url::Url,
};
use webrtc_util::Conn;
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
    let urls = if allow_loopback_test {
        Vec::new()
    } else {
        let stun_host = if base == DEFAULT_SERVICE {
            "172.245.182.117".to_owned()
        } else {
            ureq::http::Uri::try_from(base)
                .ok()
                .and_then(|uri| uri.host().map(str::to_owned))
                .ok_or_else(|| "invalid service base URI".to_string())?
        };
        vec![Url::parse_url(&format!("stun:{stun_host}:3478"))
            .map_err(|e| format!("invalid STUN URI: {e}"))?]
    };

    let mut udp_mux_holder = None;
    let udp_network = if let Some((_iface, binder)) = bound {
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
        let mux = UDPMuxDefault::new(UDPMuxParams::new(tokio_sock));
        udp_mux_holder = Some(mux.clone());
        UDPNetwork::Muxed(mux)
    } else {
        UDPNetwork::default()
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

    let agent = Agent::new(AgentConfig {
        urls,
        network_types: vec![NetworkType::Udp4, NetworkType::Udp6],
        candidate_types: vec![CandidateType::Host, CandidateType::ServerReflexive],
        interface_filter,
        ip_filter,
        udp_network,
        include_loopback: allow_loopback_test,
        multicast_dns_mode: MulticastDnsMode::Disabled,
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
    let candidates = selected_candidates(local_cands, allow_loopback);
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
            std::thread::sleep(Duration::from_millis(350));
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
