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
    url::Url,
};
use webrtc_util::Conn;
use zeroize::Zeroize;

const MAX_CANDIDATES: usize = 24;
const MAX_SIGNAL_BODY: u64 = 8192;
const MAIN_SERVICE: &str = "https://atipiu.org:8443/piulink/";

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

    fn validate(&self, key: &[u8], id: &str) -> bool {
        use subtle::ConstantTimeEq;
        // All fields in published Pion descriptions are ASCII and contain no HTML
        // metacharacters. Keep the same JSON string bytes as Go's encoding/json.
        let plain_ascii = |s: &str| {
            s.bytes()
                .all(|c| c.is_ascii_graphic() && !matches!(c, b'<' | b'>' | b'&' | b'"' | b'\\'))
        };
        if !(4..=128).contains(&self.user.len())
            || !(22..=128).contains(&self.password.len())
            || !plain_ascii(&self.user)
            || !plain_ascii(&self.password)
            || !(1..=MAX_CANDIDATES).contains(&self.candidates.len())
            || self
                .candidates
                .iter()
                .any(|line| line.len() > 240 || !line.split(' ').all(plain_ascii))
            || self.fingerprint.len() != 64
            || !self
                .fingerprint
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return false;
        }
        let expected = self.tag(key, id, "host");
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

pub(super) struct Path {
    pub agent: Agent,
    pub connection: Arc<dyn Conn + Send + Sync>,
    pub local: SocketAddr,
    pub peer: SocketAddr,
    pub fingerprint: String,
}

pub(super) async fn connect(
    base: &str,
    id: &str,
    ticket: &str,
    key: &[u8; 32],
    stopping: Arc<AtomicBool>,
) -> Result<Path, ()> {
    let stun = if base == MAIN_SERVICE {
        "172.245.182.117".to_owned()
    } else {
        ureq::http::Uri::try_from(base)
            .ok()
            .and_then(|uri| uri.host().map(str::to_owned))
            .ok_or(())?
    };
    let stun = Url::parse_url(&format!("stun:{stun}:3478")).map_err(|_| ())?;
    let agent = Agent::new(AgentConfig {
        urls: vec![stun],
        network_types: vec![NetworkType::Udp4, NetworkType::Udp6],
        candidate_types: vec![CandidateType::Host, CandidateType::ServerReflexive],
        interface_filter: Arc::new(Some(Box::new(physical))),
        ip_filter: Arc::new(Some(Box::new(usable))),
        multicast_dns_mode: MulticastDnsMode::Disabled,
        ..Default::default()
    })
    .await
    .map_err(|_| ())?;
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
    let result = exchange_and_dial(&agent, base, id, ticket, key, stopping, gathered).await;
    let (connection, local, peer, fingerprint) = match result {
        Ok(selected) => selected,
        Err(()) => {
            let _ = agent.close().await;
            return Err(());
        }
    };
    Ok(Path {
        agent,
        connection,
        local,
        peer,
        fingerprint,
    })
}

async fn exchange_and_dial(
    agent: &Agent,
    base: &str,
    id: &str,
    ticket: &str,
    key: &[u8; 32],
    stopping: Arc<AtomicBool>,
    gathered: oneshot::Receiver<()>,
) -> Result<(Arc<dyn Conn + Send + Sync>, SocketAddr, SocketAddr, String), ()> {
    agent.gather_candidates().map_err(|_| ())?;
    let _ = tokio::time::timeout(Duration::from_secs(3), gathered).await;
    let (user, password) = agent.get_local_user_credentials().await;
    let candidates = selected_candidates(agent.get_local_candidates().await.map_err(|_| ())?);
    if candidates.is_empty() {
        return Err(());
    }
    let mut description = Description {
        user,
        password,
        candidates,
        fingerprint: String::new(),
        proof: String::new(),
    };
    description.proof = URL_SAFE_NO_PAD.encode(description.tag(key, id, "source"));
    let remote = exchange(base, id, ticket, description, stopping).await?;
    if !remote.validate(key, id) {
        return Err(());
    }
    let mut good = 0;
    for line in &remote.candidates {
        if let Ok(candidate) = unmarshal_candidate(line) {
            if eligible(&candidate) {
                let candidate: Arc<dyn Candidate + Send + Sync> = Arc::new(candidate);
                agent.add_remote_candidate(&candidate).map_err(|_| ())?;
                good += 1;
            }
        }
    }
    if good == 0 {
        return Err(());
    }
    let (_stop, cancel) = mpsc::channel::<()>(1);
    let connection = agent
        .dial(cancel, remote.user.clone(), remote.password.clone())
        .await
        .map_err(|_| ())?;
    let local = connection.local_addr().map_err(|_| ())?;
    let peer = connection.remote_addr().ok_or(())?;
    Ok((connection, local, peer, remote.fingerprint.clone()))
}

async fn exchange(
    base: &str,
    id: &str,
    ticket: &str,
    info: Description,
    stopping: Arc<AtomicBool>,
) -> Result<Description, ()> {
    let endpoint = format!("{base}v2/exchange");
    let ticket = zeroize::Zeroizing::new(format!("Bearer {ticket}"));
    let mut header = ureq::http::HeaderValue::from_str(&ticket).map_err(|_| ())?;
    header.set_sensitive(true);
    let payload =
        zeroize::Zeroizing::new(serde_json::to_vec(&Exchange { id, info: &info }).map_err(|_| ())?);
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
                        .map_err(|_| ());
                }
                Ok(res) if res.status() == 204 => {}
                Err(ureq::Error::StatusCode(502 | 503 | 504)) => {}
                Err(ureq::Error::Timeout(_) | ureq::Error::Io(_)) => {}
                _ => return Err(()),
            }
            std::thread::sleep(Duration::from_millis(350));
        }
        Err(())
    })
    .await
    .map_err(|_| ())?
}

fn selected_candidates(candidates: Vec<Arc<dyn Candidate + Send + Sync>>) -> Vec<String> {
    let mut eligible: Vec<_> = candidates
        .into_iter()
        .filter(|candidate| eligible(candidate.as_ref()))
        .collect();
    if eligible.len() <= MAX_CANDIDATES {
        return eligible.iter().map(|c| c.marshal()).collect();
    }
    eligible.sort_by_key(|candidate| std::cmp::Reverse(candidate.priority()));
    let mut groups = HashSet::new();
    let (diverse, others): (Vec<_>, Vec<_>) = eligible.into_iter().partition(|candidate| {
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

fn eligible(candidate: &dyn Candidate) -> bool {
    matches!(
        candidate.network_type(),
        NetworkType::Udp4 | NetworkType::Udp6
    ) && matches!(
        candidate.candidate_type(),
        CandidateType::Host | CandidateType::ServerReflexive
    ) && usable(candidate.addr().ip())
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
