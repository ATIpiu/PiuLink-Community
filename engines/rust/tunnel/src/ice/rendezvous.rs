#[cfg(any(target_os = "macos", target_os = "ios"))]
use super::platform_mux::setup_apple_physical_mux;
#[cfg(windows)]
use super::setup_windows_physical_mux;
use super::{
    ensure_bound_interface_net, first_physical_ipv4, generate_ice_token, ice_debug_log,
    marshal_srflx_candidate, resolve_ipv4_via_direct_dns, resolve_stun_ipv4, setup_bound_ipv4,
    setup_bound_ipv6, single_ip_net, summarize_candidate_line,
    summarize_candidates_by_kind, usable, AgentSlot, Description, Exchange, Path,
    ResilientUdpSocket, SlotConfig, DEFAULT_SERVICE, MAX_CANDIDATES, MAX_SIGNAL_BODY,
};
use crate::{Role, SocketBinder};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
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
    candidate::{candidate_base::unmarshal_candidate, Candidate, CandidateType},
    mdns::MulticastDnsMode,
    network_type::NetworkType,
    udp_mux::{UDPMuxDefault, UDPMuxParams},
    udp_network::UDPNetwork,
    url::Url,
};
use webrtc_util::Conn;

pub(super) async fn create_agent_slot(
    cfg: SlotConfig,
    local_ufrag: &str,
    local_pwd: &str,
    allow_loopback_test: bool,
) -> Result<AgentSlot, String> {
    let agent = Agent::new(AgentConfig {
        urls: cfg.urls,
        local_ufrag: local_ufrag.to_owned(),
        local_pwd: local_pwd.to_owned(),
        network_types: cfg.network_types,
        candidate_types: vec![CandidateType::Host, CandidateType::ServerReflexive],
        interface_filter: cfg.interface_filter,
        ip_filter: cfg.ip_filter,
        udp_network: cfg.udp_network,
        net: cfg.custom_net,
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

    Ok(AgentSlot {
        agent: Arc::new(agent),
        mux: cfg.mux,
        gathered,
        expected_v6: cfg.expected_v6,
        remote_count: 0,
    })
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
    } else {
        Some(
            ureq::http::Uri::try_from(base)
                .ok()
                .and_then(|uri| uri.host().map(str::to_owned))
                .ok_or_else(|| "invalid service base URI".to_string())?,
        )
    };
    rendezvous_with_stun(
        base,
        stun_host,
        id,
        ticket,
        key,
        role,
        host_fingerprint,
        bound,
        allow_loopback_test,
        stopping,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn rendezvous_with_stun(
    base: &str,
    stun_host: Option<String>,
    id: &str,
    ticket: &str,
    key: &[u8; 32],
    role: Role,
    host_fingerprint: Option<&str>,
    bound: Option<(&str, &SocketBinder)>,
    allow_loopback_test: bool,
    stopping: Arc<AtomicBool>,
) -> Result<Path, String> {
    let mut bound_srflx = None;
    let mut slot_configs: Vec<SlotConfig> = Vec::new();

    if let Some((iface, binder)) = bound {
        let mut built_any = false;

        if let Some((v4_sock, local_v4, srflx)) =
            setup_bound_ipv4(iface, binder, stun_host.as_deref()).await?
        {
            bound_srflx = srflx;
            let mux = UDPMuxDefault::new(UDPMuxParams::new(ResilientUdpSocket::new(v4_sock)));
            let expected_iface = iface.to_owned();
            slot_configs.push(SlotConfig {
                udp_network: UDPNetwork::Muxed(mux.clone()),
                mux: Some(mux),
                urls: Vec::new(),
                network_types: vec![NetworkType::Udp4],
                interface_filter: Arc::new(Some(Box::new(move |name: &str| {
                    name == expected_iface && physical(name)
                }))),
                ip_filter: Arc::new(Some(Box::new(usable))),
                custom_net: Some(ensure_bound_interface_net(iface, local_v4)),
                expected_v6: Some(false),
            });
            built_any = true;
        }

        if let Some((v6_sock, local_v6)) = setup_bound_ipv6(iface, binder) {
            let mux = UDPMuxDefault::new(UDPMuxParams::new(ResilientUdpSocket::new(v6_sock)));
            let expected_iface = iface.to_owned();
            slot_configs.push(SlotConfig {
                udp_network: UDPNetwork::Muxed(mux.clone()),
                mux: Some(mux),
                urls: Vec::new(),
                network_types: vec![NetworkType::Udp6],
                interface_filter: Arc::new(Some(Box::new(move |name: &str| {
                    name == expected_iface && physical(name)
                }))),
                ip_filter: Arc::new(Some(Box::new(usable))),
                custom_net: Some(single_ip_net(iface, IpAddr::V6(local_v6))),
                expected_v6: Some(true),
            });
            built_any = true;
        }

        if !built_any {
            return Err("no direct UDP candidates on bound interface".into());
        }
    } else {
        #[cfg(windows)]
        if !allow_loopback_test {
            let setup = setup_windows_physical_mux(stun_host.as_deref()).await?;
            if let Some(v4) = setup.v4 {
                bound_srflx = v4.bound_srflx;
                let mux = UDPMuxDefault::new(UDPMuxParams::new(ResilientUdpSocket::new(v4.sock)));
                let expected_iface = v4.iface_name.clone();
                slot_configs.push(SlotConfig {
                    udp_network: UDPNetwork::Muxed(mux.clone()),
                    mux: Some(mux),
                    urls: Vec::new(),
                    network_types: vec![NetworkType::Udp4],
                    interface_filter: Arc::new(Some(Box::new(move |name: &str| {
                        name == expected_iface && physical(name)
                    }))),
                    ip_filter: Arc::new(Some(Box::new(usable))),
                    custom_net: Some(v4.net),
                    expected_v6: Some(false),
                });
            }
            if let Some(v6) = setup.v6 {
                let mux = UDPMuxDefault::new(UDPMuxParams::new(ResilientUdpSocket::new(v6.sock)));
                let expected_iface = v6.iface_name.clone();
                slot_configs.push(SlotConfig {
                    udp_network: UDPNetwork::Muxed(mux.clone()),
                    mux: Some(mux),
                    urls: Vec::new(),
                    network_types: vec![NetworkType::Udp6],
                    interface_filter: Arc::new(Some(Box::new(move |name: &str| {
                        name == expected_iface && physical(name)
                    }))),
                    ip_filter: Arc::new(Some(Box::new(usable))),
                    custom_net: Some(v6.net),
                    expected_v6: Some(true),
                });
            }
        }

        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if !allow_loopback_test {
            if let Ok(setup) = setup_apple_physical_mux(stun_host.as_deref()).await {
                if let Some(v4) = setup.v4 {
                    bound_srflx = v4.bound_srflx;
                    let mux = UDPMuxDefault::new(UDPMuxParams::new(ResilientUdpSocket::new(v4.sock)));
                    let expected_iface = v4.iface_name.clone();
                    slot_configs.push(SlotConfig {
                        udp_network: UDPNetwork::Muxed(mux.clone()),
                        mux: Some(mux),
                        urls: Vec::new(),
                        network_types: vec![NetworkType::Udp4],
                        interface_filter: Arc::new(Some(Box::new(move |name: &str| {
                            name == expected_iface && physical(name)
                        }))),
                        ip_filter: Arc::new(Some(Box::new(usable))),
                        custom_net: Some(v4.net),
                        expected_v6: Some(false),
                    });
                }
                if let Some(v6) = setup.v6 {
                    let mux = UDPMuxDefault::new(UDPMuxParams::new(ResilientUdpSocket::new(v6.sock)));
                    let expected_iface = v6.iface_name.clone();
                    slot_configs.push(SlotConfig {
                        udp_network: UDPNetwork::Muxed(mux.clone()),
                        mux: Some(mux),
                        urls: Vec::new(),
                        network_types: vec![NetworkType::Udp6],
                        interface_filter: Arc::new(Some(Box::new(move |name: &str| {
                            name == expected_iface && physical(name)
                        }))),
                        ip_filter: Arc::new(Some(Box::new(usable))),
                        custom_net: Some(v6.net),
                        expected_v6: Some(true),
                    });
                }
            }
        }

        if slot_configs.is_empty() {
            let urls = if let Some(ref host) = stun_host {
                let resolved_host = match resolve_stun_ipv4(host, 3478).await {
                    Some(addr) => addr.ip().to_string(),
                    None => {
                        let bind_ip = first_physical_ipv4().unwrap_or(Ipv4Addr::UNSPECIFIED);
                        let direct = match tokio::net::UdpSocket::bind(SocketAddr::from((bind_ip, 0))).await {
                            Ok(sock) => resolve_ipv4_via_direct_dns(&sock, host, 3478).await,
                            Err(_) => match tokio::net::UdpSocket::bind("0.0.0.0:0").await {
                                Ok(sock) => resolve_ipv4_via_direct_dns(&sock, host, 3478).await,
                                Err(_) => None,
                            },
                        };
                        direct
                            .map(|addr| addr.ip().to_string())
                            .unwrap_or_else(|| host.clone())
                    }
                };
                let stun_authority =
                    if resolved_host.contains(':') && !resolved_host.starts_with('[') {
                        format!("[{resolved_host}]")
                    } else {
                        resolved_host
                    };
                vec![Url::parse_url(&format!("stun:{stun_authority}:3478"))
                    .map_err(|e| format!("invalid STUN URI: {e}"))?]
            } else {
                Vec::new()
            };
            let interface_filter: Arc<Option<Box<dyn Fn(&str) -> bool + Send + Sync>>> =
                if allow_loopback_test {
                    Arc::new(None)
                } else {
                    Arc::new(Some(Box::new(physical)))
                };
            let ip_filter: Arc<Option<Box<dyn Fn(IpAddr) -> bool + Send + Sync>>> =
                if allow_loopback_test {
                    Arc::new(Some(Box::new(|ip: IpAddr| ip.is_loopback())))
                } else {
                    Arc::new(Some(Box::new(usable)))
                };
            slot_configs.push(SlotConfig {
                udp_network: UDPNetwork::default(),
                mux: None,
                urls,
                network_types: vec![NetworkType::Udp4, NetworkType::Udp6],
                interface_filter,
                ip_filter,
                custom_net: None,
                expected_v6: None,
            });
        }
    }

    let local_ufrag = generate_ice_token(16);
    let local_pwd = generate_ice_token(32);

    let mut slots = Vec::with_capacity(slot_configs.len());
    for cfg in slot_configs {
        match create_agent_slot(cfg, &local_ufrag, &local_pwd, allow_loopback_test).await {
            Ok(slot) => slots.push(slot),
            Err(err) => {
                for s in slots {
                    s.close().await;
                }
                return Err(err);
            }
        }
    }

    exchange_and_connect(
        slots,
        local_ufrag,
        local_pwd,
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
    )
    .await
}


#[allow(clippy::too_many_arguments)]
pub(super) async fn exchange_and_connect(
    mut slots: Vec<AgentSlot>,
    local_ufrag: String,
    local_pwd: String,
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
) -> Result<Path, String> {
    for slot in &slots {
        if let Err(err) = slot.agent.gather_candidates() {
            for s in slots {
                s.close().await;
            }
            return Err(format!("gather ICE candidates: {err}"));
        }
    }

    for slot in &mut slots {
        let _ = tokio::time::timeout(Duration::from_millis(2200), &mut slot.gathered).await;
    }

    let mut gathered_cands = Vec::new();
    for slot in &slots {
        match slot.agent.get_local_candidates().await {
            Ok(list) => gathered_cands.extend(list),
            Err(err) => {
                for s in slots {
                    s.close().await;
                }
                return Err(format!("read ICE candidates: {err}"));
            }
        }
    }

    let mut candidates = selected_candidates(gathered_cands, allow_loopback);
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
        for s in slots {
            s.close().await;
        }
        return Err("no direct UDP candidates on physical interfaces".into());
    }

    let local_summary = summarize_candidates_by_kind(&candidates);
    ice_debug_log(&format!(
        "[ICE_DEBUG][{}] local candidates ({}): {:?}",
        role.as_str(),
        candidates.len(),
        candidates
            .iter()
            .map(|c| summarize_candidate_line(c))
            .collect::<Vec<_>>()
    ));

    let own_fp = host_fingerprint.unwrap_or("").to_owned();
    let mut description = Description {
        user: local_ufrag,
        password: local_pwd,
        candidates,
        fingerprint: own_fp.clone(),
        proof: String::new(),
    };
    description.proof = URL_SAFE_NO_PAD.encode(description.tag(key, id, role.as_str()));
    let local_count = description.candidates.len();

    let remote = match exchange(base, id, ticket, description, stopping).await {
        Ok(remote) => remote,
        Err(err) => {
            for s in slots {
                s.close().await;
            }
            return Err(err);
        }
    };

    let peer_role = match role {
        Role::Source => Role::Host,
        Role::Host => Role::Source,
    };
    if !remote.validate(key, id, peer_role, allow_loopback) {
        for s in slots {
            s.close().await;
        }
        return Err("peer description authentication failed".into());
    }

    let remote_summary = summarize_candidates_by_kind(&remote.candidates);
    ice_debug_log(&format!(
        "[ICE_DEBUG][{}] received remote candidates ({}): {:?}",
        role.as_str(),
        remote.candidates.len(),
        remote
            .candidates
            .iter()
            .map(|c| summarize_candidate_line(c))
            .collect::<Vec<_>>()
    ));

    let mut good = 0usize;
    let mut has_remote_v6 = false;
    for line in &remote.candidates {
        if let Ok(candidate) = unmarshal_candidate(line) {
            if eligible(&candidate, allow_loopback) {
                let is_v6 = matches!(candidate.network_type(), NetworkType::Udp6);
                if is_v6 {
                    has_remote_v6 = true;
                }
                let candidate: Arc<dyn Candidate + Send + Sync> = Arc::new(candidate);
                let mut added_to_any = false;
                for slot in &mut slots {
                    let family_matches = match slot.expected_v6 {
                        None => true,
                        Some(expect_v6) => expect_v6 == is_v6,
                    };
                    if family_matches {
                        if let Err(err) = slot.agent.add_remote_candidate(&candidate) {
                            for s in slots {
                                s.close().await;
                            }
                            return Err(format!("add remote candidate: {err}"));
                        }
                        slot.remote_count += 1;
                        added_to_any = true;
                    }
                }
                if added_to_any {
                    good += 1;
                }
            } else {
                ice_debug_log(&format!(
                    "[ICE_DEBUG][{}] skipped ineligible remote candidate: {}",
                    role.as_str(),
                    summarize_candidate_line(line)
                ));
            }
        }
    }

    let summary_text = format!(
        "local {local_count} [{local_summary}], remote {good} [{remote_summary}]"
    );

    if good == 0 || !slots.iter().any(|s| s.remote_count > 0) {
        for s in slots {
            s.close().await;
        }
        return Err(format!("no usable remote UDP candidates ({summary_text})"));
    }

    // Close any family slot with zero matching remote candidates up front.
    let mut active_slots = Vec::with_capacity(slots.len());
    for slot in slots {
        if slot.remote_count == 0 {
            slot.close().await;
        } else {
            active_slots.push(slot);
        }
    }

    let has_v6_slot = active_slots.iter().any(|s| s.expected_v6 == Some(true));
    let stagger_v4 = role == Role::Source && has_v6_slot && has_remote_v6;

    let check_timeout = if bound_bearer {
        Duration::from_secs(9)
    } else {
        Duration::from_secs(18)
    };
    let deadline = tokio::time::Instant::now() + check_timeout;

    let run_wave = |wave_slots: &[AgentSlot],
                    wave_deadline: tokio::time::Instant,
                    r_user_base: &str,
                    r_pwd_base: &str| {
        let mut set: tokio::task::JoinSet<(
            usize,
            Result<(Arc<dyn Conn + Send + Sync>, SocketAddr, SocketAddr), String>,
        )> = tokio::task::JoinSet::new();
        for (idx, slot) in wave_slots.iter().enumerate() {
            let agent = slot.agent.clone();
            let r_user = r_user_base.to_owned();
            let r_pwd = r_pwd_base.to_owned();
            set.spawn(async move {
                let (_stop, cancel) = mpsc::channel::<()>(1);
                let conn_res = match role {
                    Role::Source => agent
                        .dial(cancel, r_user, r_pwd)
                        .await
                        .map(|c| c as Arc<dyn Conn + Send + Sync>),
                    Role::Host => agent
                        .accept(cancel, r_user, r_pwd)
                        .await
                        .map(|c| c as Arc<dyn Conn + Send + Sync>),
                };
                let mapped = conn_res
                    .map_err(|e| e.to_string())
                    .and_then(|conn| {
                        let local = conn
                            .local_addr()
                            .map_err(|e| format!("missing local ICE addr: {e}"))?;
                        let peer = conn
                            .remote_addr()
                            .ok_or_else(|| "missing selected UDP pair".to_string())?;
                        Ok((conn, local, peer))
                    });
                (idx, mapped)
            });
        }
        async move {
            let mut winner: Option<(usize, Arc<dyn Conn + Send + Sync>, SocketAddr, SocketAddr)> =
                None;
            let mut last_err: Option<String> = None;
            let mut timed_out = false;
            while winner.is_none() && !set.is_empty() {
                match tokio::time::timeout_at(wave_deadline, set.join_next()).await {
                    Err(_) => {
                        timed_out = true;
                        break;
                    }
                    Ok(None) => break,
                    Ok(Some(Err(join_err))) => {
                        last_err = Some(join_err.to_string());
                    }
                    Ok(Some(Ok((idx, Ok((conn, local, peer)))))) => {
                        winner = Some((idx, conn, local, peer));
                        break;
                    }
                    Ok(Some(Ok((_idx, Err(err))))) => {
                        last_err = Some(err);
                    }
                }
            }
            set.abort_all();
            (winner, last_err, timed_out)
        }
    };

    let (mut active_slots, winner, last_err, timed_out) = if stagger_v4 {
        // Prefer IPv6 first, then close IPv6 cleanly before dialing IPv4 so Host and Source
        // never suffer dual-stack split-brain nomination across separate family agents.
        let (v6_slots, other_slots): (Vec<_>, Vec<_>) = active_slots
            .into_iter()
            .partition(|s| s.expected_v6 == Some(true));
        let v6_budget = Duration::from_secs(3).min(check_timeout / 2);
        let v6_deadline = (tokio::time::Instant::now() + v6_budget).min(deadline);
        let (v6_winner, v6_err, v6_timeout) =
            run_wave(&v6_slots, v6_deadline, &remote.user, &remote.password).await;
        if v6_winner.is_some() || other_slots.is_empty() {
            for slot in other_slots {
                slot.close().await;
            }
            (v6_slots, v6_winner, v6_err, v6_timeout)
        } else {
            for slot in v6_slots {
                slot.close().await;
            }
            let (v4_winner, v4_err, v4_timeout) =
                run_wave(&other_slots, deadline, &remote.user, &remote.password).await;
            (other_slots, v4_winner, v4_err.or(v6_err), v4_timeout)
        }
    } else {
        let (winner, last_err, timed_out) =
            run_wave(&active_slots, deadline, &remote.user, &remote.password).await;
        (active_slots, winner, last_err, timed_out)
    };

    if let Some((win_idx, connection, local, peer)) = winner {
        let mut winning_slot = None;
        for (idx, slot) in active_slots.drain(..).enumerate() {
            if idx == win_idx {
                winning_slot = Some(slot);
            } else {
                slot.close().await;
            }
        }
        let slot = winning_slot.expect("winning slot must exist");
        let fp = match role {
            Role::Source => remote.fingerprint.clone(),
            Role::Host => own_fp,
        };
        return Ok(Path {
            agent: slot.agent,
            connection,
            local,
            peer,
            fingerprint: fp,
            _udp_mux: slot.mux,
        });
    }

    for slot in active_slots {
        slot.close().await;
    }

    if timed_out {
        Err(format!("direct ICE checks timed out ({summary_text})"))
    } else {
        Err(format!(
            "direct ICE checks failed ({summary_text}): {}",
            last_err.unwrap_or_else(|| "no valid candidate pair".to_owned())
        ))
    }
}

const EXCHANGE_BASE_DELAY: Duration = Duration::from_millis(150);
const EXCHANGE_ERROR_MAX_DELAY: Duration = Duration::from_millis(1000);
const EXCHANGE_NO_CONTENT_FAST_WINDOW: Duration = Duration::from_secs(3);
const EXCHANGE_NO_CONTENT_MEDIUM_WINDOW: Duration = Duration::from_secs(10);
const EXCHANGE_NO_CONTENT_MEDIUM_DELAY: Duration = Duration::from_millis(300);
const EXCHANGE_NO_CONTENT_SLOW_DELAY: Duration = Duration::from_millis(500);

#[derive(Default)]
struct ExchangeBackoff {
    consecutive_errors: u32,
    no_content_since: Option<std::time::Instant>,
}

impl ExchangeBackoff {
    fn on_no_content(&mut self, now: std::time::Instant) -> Duration {
        self.consecutive_errors = 0;
        let since = *self.no_content_since.get_or_insert(now);
        let elapsed = now.saturating_duration_since(since);
        if elapsed < EXCHANGE_NO_CONTENT_FAST_WINDOW {
            EXCHANGE_BASE_DELAY
        } else if elapsed < EXCHANGE_NO_CONTENT_MEDIUM_WINDOW {
            EXCHANGE_NO_CONTENT_MEDIUM_DELAY
        } else {
            EXCHANGE_NO_CONTENT_SLOW_DELAY
        }
    }

    fn on_transient_error(&mut self) -> Duration {
        self.no_content_since = None;
        let shift = self.consecutive_errors.min(4);
        self.consecutive_errors = self.consecutive_errors.saturating_add(1);
        let factor = 1u64 << shift;
        Duration::from_millis((EXCHANGE_BASE_DELAY.as_millis() as u64).saturating_mul(factor))
            .min(EXCHANGE_ERROR_MAX_DELAY)
    }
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
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let mut backoff = ExchangeBackoff::default();
        while !stopping.load(Ordering::Acquire) {
            if std::time::Instant::now() >= deadline {
                return Err("ICE signaling timed out".into());
            }
            let res = client
                .post(&endpoint)
                .content_type("application/json")
                .header("Authorization", header.clone())
                .send(payload.as_slice());
            let delay = match res {
                Ok(res) if res.status() == 200 => {
                    match res
                        .into_body()
                        .into_with_config()
                        .limit(MAX_SIGNAL_BODY)
                        .read_json()
                    {
                        Ok(desc) => return Ok(desc),
                        Err(ureq::Error::Timeout(_) | ureq::Error::Io(_)) => {
                            backoff.on_transient_error()
                        }
                        Err(e) => return Err(format!("invalid signaling response: {e}")),
                    }
                }
                Ok(res) if res.status() == 204 => backoff.on_no_content(std::time::Instant::now()),
                Err(ureq::Error::StatusCode(502 | 503 | 504)) => backoff.on_transient_error(),
                Err(ureq::Error::Timeout(_) | ureq::Error::Io(_)) => backoff.on_transient_error(),
                Ok(res) => return Err(format!("ICE signaling HTTP {}", res.status())),
                Err(e) => return Err(format!("ICE signaling unavailable: {e}")),
            };
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Err("ICE signaling timed out".into());
            }
            std::thread::sleep(delay.min(remaining));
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

pub(super) fn eligible(candidate: &dyn Candidate, allow_loopback: bool) -> bool {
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

pub(super) fn physical(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if name == "lo" || name == "lo0" || name.starts_with("loopback") {
        return false;
    }
    name.starts_with("vethernet (wsl")
        || ![
            "tailscale",
            "tun",
            "tap",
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
            "virbr",
            "br-",
            "vmware",
            "virtualbox",
            "vbox",
            "docker",
            "awdl",
            "llw",
            "anpi",
            "bridge",
            "gif",
            "stf",
            "ppp",
            "wg",
            "dummy",
            "ipsec",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exchange_backoff_caps_exponential_error_delays_and_resets_on_204() {
        let mut backoff = ExchangeBackoff::default();
        assert_eq!(backoff.on_transient_error(), Duration::from_millis(150));
        assert_eq!(backoff.on_transient_error(), Duration::from_millis(300));
        assert_eq!(backoff.on_transient_error(), Duration::from_millis(600));
        assert_eq!(backoff.on_transient_error(), Duration::from_millis(1000));
        assert_eq!(backoff.on_transient_error(), Duration::from_millis(1000));

        // Receiving 204 resets consecutive error backoff.
        let t0 = std::time::Instant::now();
        assert_eq!(backoff.on_no_content(t0), Duration::from_millis(150));
        assert_eq!(backoff.on_transient_error(), Duration::from_millis(150));
    }

    #[test]
    fn exchange_backoff_steps_204_polling_after_fast_window() {
        let mut backoff = ExchangeBackoff::default();
        let t0 = std::time::Instant::now();
        assert_eq!(backoff.on_no_content(t0), Duration::from_millis(150));
        assert_eq!(
            backoff.on_no_content(t0 + Duration::from_millis(2999)),
            Duration::from_millis(150)
        );
        assert_eq!(
            backoff.on_no_content(t0 + Duration::from_secs(3)),
            Duration::from_millis(300)
        );
        assert_eq!(
            backoff.on_no_content(t0 + Duration::from_millis(9999)),
            Duration::from_millis(300)
        );
        assert_eq!(
            backoff.on_no_content(t0 + Duration::from_secs(10)),
            Duration::from_millis(500)
        );
        assert_eq!(
            backoff.on_no_content(t0 + Duration::from_secs(25)),
            Duration::from_millis(500)
        );
    }
}

