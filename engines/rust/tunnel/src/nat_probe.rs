use crate::{
    net_iface::{V4IfaceAddr, V6IfaceAddr},
    stun::{
        probe_binding, probe_stun_batch_ordered, resolve_ipv4_addr, resolve_secondary_stun_v4_many,
        resolve_stun_v6_many, StunBatchEntry, DEFAULT_STUN_DELAYS_MS,
        STUN_ALT_PORT, STUN_PRIMARY_PORT,
    },
    transport::{UdpSocketFactory, UdpSocketLike},
    upnp::{try_map_port, UpnpLease},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::oneshot;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NatKind {
    Open,
    Cone,
    SymPortPreserve,
    SymEasyInc,
    SymEasyDec,
    SymHard,
    MultiWan,
    Unknown,
}

impl NatKind {
    pub fn is_symmetric(self) -> bool {
        matches!(
            self,
            Self::SymPortPreserve | Self::SymEasyInc | Self::SymEasyDec | Self::SymHard
        )
    }

    pub fn is_easy_sym(self) -> bool {
        matches!(
            self,
            Self::SymPortPreserve | Self::SymEasyInc | Self::SymEasyDec
        )
    }

    pub fn is_hard_sym(self) -> bool {
        matches!(self, Self::SymHard)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortPoolHint {
    Iana49k,
    High32k,
    Full,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecondaryPoolAnchor {
    pub anchor: SocketAddr,
    pub delta: i16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EgressNatProfile {
    pub ip: IpAddr,
    pub kind: NatKind,
    pub delta: i16,
    pub anchor: SocketAddr,
    #[serde(default)]
    pub samples: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NatProfile {
    pub v4_kind: NatKind,
    pub v4_delta: i16,
    pub v4_port_hint: PortPoolHint,
    pub v6_reachable: bool,
    pub upnp_mapped: bool,
    #[serde(default)]
    pub v4_anchor: Option<SocketAddr>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub v4_egress: Vec<EgressNatProfile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub v4_secondary_pools: Vec<SecondaryPoolAnchor>,
}

pub struct ProbeResult {
    pub profile: NatProfile,
    pub v4_sock: Option<Arc<dyn UdpSocketLike>>,
    pub v4_iface: Option<V4IfaceAddr>,
    pub v4_local: Option<SocketAddr>,
    pub v4_srflx: Vec<SocketAddr>,
    pub v4_upnp: Option<UpnpLease>,
    pub pending_upnp: Option<oneshot::Receiver<Option<UpnpLease>>>,
    pub v6_sock: Option<Arc<dyn UdpSocketLike>>,
    pub v6_iface: Option<V6IfaceAddr>,
    pub v6_local: Option<SocketAddr>,
    pub v6_srflx: Option<SocketAddr>,
    pub lan_v4: Vec<SocketAddr>,
    pub extra_v4_socks: Vec<(Arc<dyn UdpSocketLike>, SocketAddr)>,
    pub primary_stun_v4: Option<SocketAddr>,
    pub secondary_stun_v4: Option<SocketAddr>,
    pub v4_observed_ordered: Vec<SocketAddr>,
    pub v4_samples: usize,
    pub v4_s2_mapped: Option<SocketAddr>,
    pub v4_egress_stun_ips: HashMap<IpAddr, HashSet<IpAddr>>,
}

impl ProbeResult {
    /// Incorporates an extra STUN binding sample (e.g. from `ack.extra_stun`) and
    /// recalculates `v4_kind`, `v4_delta`, `v4_port_hint`, and `v4_anchor`.
    pub fn reclassify_with_extra_sample(&mut self, mapped: SocketAddr, distinct_stun_ip: bool) {
        self.reclassify_with_extra_sample_from(mapped, None, distinct_stun_ip);
    }

    /// Incorporates an extra STUN binding sample along with the responding STUN server IP
    /// (when known) so per-egress `distinct_stun_ip` tracking matches `classify_v4_egress_profiles`.
    pub fn reclassify_with_extra_sample_from(
        &mut self,
        mapped: SocketAddr,
        stun_ip: Option<IpAddr>,
        distinct_stun_ip: bool,
    ) {
        self.v4_samples = self.v4_samples.saturating_add(1);
        if let Some(sip) = stun_ip {
            self.v4_egress_stun_ips
                .entry(mapped.ip())
                .or_default()
                .insert(sip);
        }
        if self.v4_observed_ordered.is_empty() && !self.v4_srflx.is_empty() {
            self.v4_observed_ordered = self.v4_srflx.clone();
        }
        self.v4_observed_ordered.push(mapped);
        let observed = self.v4_observed_ordered.clone();
        if !self.v4_srflx.contains(&mapped) {
            self.v4_srflx.push(mapped);
        }
        let Some(local) = self.v4_local else {
            return;
        };
        let total_distinct_stun_ips = self
            .v4_egress_stun_ips
            .values()
            .flatten()
            .copied()
            .collect::<HashSet<_>>()
            .len();
        let has_multi_ip_stun = if stun_ip.is_some() {
            total_distinct_stun_ips >= 2
        } else {
            total_distinct_stun_ips >= 2 || (distinct_stun_ip && self.v4_samples >= 2)
        };
        let (kind, delta, hint) = classify_v4_nat_with_distinct_ips(
            local,
            &observed,
            self.v4_s2_mapped,
            self.v4_upnp.as_ref(),
            has_multi_ip_stun,
        );
        let anchor = compute_v4_anchor(
            kind,
            delta,
            &observed,
            self.v4_s2_mapped,
            self.v4_upnp.as_ref(),
        );
        self.profile.v4_kind = kind;
        self.profile.v4_delta = delta_or_zero(kind, delta);
        self.profile.v4_port_hint = hint;
        self.profile.v4_anchor = anchor;
        if kind == NatKind::MultiWan {
            if self.profile.v4_egress.is_empty() {
                // First transition into MultiWan: rebuild the complete egress list from all
                // deduplicated v4_srflx samples so the initial primary egress IP (IP_1) is
                // included with accurate sample counts.
                let mut order: Vec<IpAddr> = Vec::new();
                let mut buckets: HashMap<IpAddr, (Vec<SocketAddr>, HashSet<IpAddr>)> =
                    HashMap::new();
                for &addr in &self.v4_srflx {
                    let entry = buckets.entry(addr.ip()).or_insert_with(|| {
                        order.push(addr.ip());
                        let stun_ips = self
                            .v4_egress_stun_ips
                            .get(&addr.ip())
                            .cloned()
                            .unwrap_or_default();
                        (Vec::new(), stun_ips)
                    });
                    entry.0.push(addr);
                }
                self.profile.v4_egress =
                    classify_v4_egress_profiles_inner(local, order, buckets, self.v4_s2_mapped);
                if let Some(first) = self.profile.v4_egress.first() {
                    self.profile.v4_anchor = Some(first.anchor);
                }
            } else {
                let mut ip_obs: Vec<SocketAddr> = observed
                    .iter()
                    .copied()
                    .filter(|a| a.ip() == mapped.ip())
                    .collect();
                if !ip_obs.contains(&mapped) {
                    ip_obs.push(mapped);
                }
                let s2_for_ip = self.v4_s2_mapped.filter(|a| a.ip() == mapped.ip());
                let egress_has_multi_ip = self
                    .v4_egress_stun_ips
                    .get(&mapped.ip())
                    .is_some_and(|stun_ips| stun_ips.len() >= 2);
                let (ip_kind, ip_delta, _) = classify_v4_nat_with_distinct_ips(
                    local,
                    &ip_obs,
                    s2_for_ip,
                    None,
                    egress_has_multi_ip,
                );
                let ip_anchor = compute_v4_anchor(ip_kind, ip_delta, &ip_obs, s2_for_ip, None)
                    .unwrap_or(mapped);
                if let Some(entry) = self
                    .profile
                    .v4_egress
                    .iter_mut()
                    .find(|e| e.ip == mapped.ip())
                {
                    entry.kind = ip_kind;
                    entry.delta = delta_or_zero(ip_kind, ip_delta);
                    entry.anchor = ip_anchor;
                    entry.samples = entry.samples.saturating_add(1);
                } else if self.profile.v4_egress.len() < 4 {
                    let samples = ip_obs.len().min(u8::MAX as usize) as u8;
                    self.profile.v4_egress.push(EgressNatProfile {
                        ip: mapped.ip(),
                        kind: ip_kind,
                        delta: delta_or_zero(ip_kind, ip_delta),
                        anchor: ip_anchor,
                        samples,
                    });
                }
            }
            self.profile.v4_secondary_pools = compute_multiwan_secondary_pools(
                &observed,
                self.v4_s2_mapped,
                &self.profile.v4_egress,
            );
        } else if kind.is_symmetric() {
            self.profile.v4_secondary_pools =
                compute_secondary_pools(&observed, self.v4_s2_mapped, anchor);
        } else {
            self.profile.v4_secondary_pools.clear();
        }
    }
}

async fn resolve_stun_v6_targets(host: &str, extra_stun: &[String]) -> Vec<SocketAddr> {
    resolve_stun_v6_many(Some(host), extra_stun, 3).await
}

/// Default total wall-clock budget for `probe_nat_profile` so stalled DNS/STUN/UPnP
/// never prevents the client from starting signaling and sending `Hello`.
pub const DEFAULT_PROBE_NAT_DEADLINE: Duration = Duration::from_millis(4000);
const DEFAULT_DNS_RESOLVE_TIMEOUT: Duration = Duration::from_millis(2000);

pub async fn probe_nat_profile(
    factory: Arc<dyn UdpSocketFactory>,
    stun_host: Option<&str>,
    stun_override: Option<Vec<SocketAddr>>,
    stun_v6_override: Option<SocketAddr>,
    extra_stun: &[String],
) -> ProbeResult {
    probe_nat_profile_with_deadline(
        factory,
        stun_host,
        stun_override,
        stun_v6_override,
        extra_stun,
        DEFAULT_PROBE_NAT_DEADLINE,
    )
    .await
}

pub async fn probe_nat_profile_with_deadline(
    factory: Arc<dyn UdpSocketFactory>,
    stun_host: Option<&str>,
    stun_override: Option<Vec<SocketAddr>>,
    stun_v6_override: Option<SocketAddr>,
    extra_stun: &[String],
    max_duration: Duration,
) -> ProbeResult {
    let deadline = tokio::time::Instant::now() + max_duration;
    let v4_ifaces = factory.local_v4_ifaces();
    let v6_ifaces = factory.local_v6_ifaces();

    // Resolve primary IPv4, secondary IPv4 (2 distinct backup IPs), and IPv6 STUN endpoints concurrently,
    // bounded by both DEFAULT_DNS_RESOLVE_TIMEOUT and the overall probe deadline.
    let no_primary = IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED);
    let dns_budget = deadline
        .saturating_duration_since(tokio::time::Instant::now())
        .min(DEFAULT_DNS_RESOLVE_TIMEOUT);
    let has_stun_override = stun_override.is_some();
    let (resolved_v4_p1, stun_v6_targets, resolved_v4_secs) = if dns_budget.is_zero() {
        (None, stun_v6_override.into_iter().collect::<Vec<_>>(), Vec::new())
    } else {
        // Timeout each DNS lookup independently so a stalled secondary or IPv6 STUN lookup
        // never discards an already-resolved primary STUN endpoint (e.g. IP literal 47.93.41.226).
        let v4_fut = async {
            if has_stun_override {
                None
            } else if let Some(host) = stun_host {
                tokio::time::timeout(dns_budget, resolve_ipv4_addr(host, STUN_PRIMARY_PORT))
                    .await
                    .unwrap_or(None)
            } else {
                None
            }
        };
        let v6_fut = async {
            if let Some(ov) = stun_v6_override {
                vec![ov]
            } else if v6_ifaces.is_empty() {
                Vec::new()
            } else if let Some(host) = stun_host {
                tokio::time::timeout(dns_budget, resolve_stun_v6_targets(host, extra_stun))
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            }
        };
        let sec_fut = async {
            if has_stun_override || stun_host.is_none() {
                Vec::new()
            } else {
                tokio::time::timeout(
                    dns_budget,
                    resolve_secondary_stun_v4_many(extra_stun, no_primary, 4),
                )
                .await
                .unwrap_or_default()
            }
        };
        tokio::join!(v4_fut, v6_fut, sec_fut)
    };

    let mut stun_targets: Vec<SocketAddr> = Vec::new();
    if let Some(ov) = stun_override {
        stun_targets = ov;
    } else {
        let mut seen_ips = HashSet::new();
        if let Some(p1) = resolved_v4_p1 {
            stun_targets.push(p1);
            stun_targets.push(SocketAddr::new(p1.ip(), STUN_ALT_PORT));
            seen_ips.insert(p1.ip());
        }
        let mut added_sec = 0usize;
        for sec in resolved_v4_secs {
            if seen_ips.insert(sec.ip()) {
                stun_targets.push(sec);
                added_sec += 1;
                if added_sec >= 4 {
                    break;
                }
            }
        }
    }

    // Bind primary v4 socket early so UPnP discovery can race concurrently with STUN probing.
    let mut prebound_first_v4: Option<(Arc<dyn UdpSocketLike>, V4IfaceAddr, SocketAddr)> = None;
    let mut mapped_local = None;
    let mut upnp_rx: Option<oneshot::Receiver<Option<UpnpLease>>> = None;
    if let Some(first_iface) = v4_ifaces.first().cloned() {
        if let Some((s1, local)) = bind_v4_prefer_remembered(factory.as_ref(), &first_iface) {
            if !first_iface.ip.is_unspecified() && local.port() != 0 {
                let (tx, rx) = oneshot::channel();
                let f_clone = factory.clone();
                let lip = first_iface.ip;
                let lport = local.port();
                tokio::spawn(async move {
                    let _ = tx.send(try_map_port(f_clone.as_ref(), lip, lport).await);
                });
                mapped_local = Some(local);
                upnp_rx = Some(rx);
            }
            prebound_first_v4 = Some((s1, first_iface, local));
        }
    }

    let fallback_prebound_v4 = prebound_first_v4.clone();
    let v4_probe_fut = async {
        let mut chosen_v4: Option<(
            Arc<dyn UdpSocketLike>,
            V4IfaceAddr,
            SocketAddr,
            Vec<StunBatchEntry>,
            Option<SocketAddr>,
        )> = None;
        let mut bound_ifaces = Vec::new();

        for (idx, iface) in v4_ifaces.iter().enumerate() {
            let bound_pair = if idx == 0 {
                prebound_first_v4
                    .take()
                    .map(|(s, _, l)| (s, l))
            } else {
                bind_v4_prefer_remembered(factory.as_ref(), iface)
            };
            let Some((s1, local)) = bound_pair else {
                continue;
            };
            if stun_targets.is_empty() {
                chosen_v4 = Some((s1, iface.clone(), local, Vec::new(), None));
                break;
            }
            if bound_ifaces.len() < 8 {
                bound_ifaces.push((s1, iface.clone(), local));
            }
        }

        if chosen_v4.is_none() && !bound_ifaces.is_empty() {
            let total_v4 = bound_ifaces.len();
            let mut set = tokio::task::JoinSet::new();
            for (idx, (s1, iface, local)) in bound_ifaces.into_iter().enumerate() {
                let s2 = factory.bind_v4(iface.ip, 0, iface.if_index).ok();
                let targets = stun_targets.clone();
                set.spawn(async move {
                    // Probe s1 alone first (with micro-stagger inside probe_stun_batch_ordered) so
                    // s1 and s2 never interleave NAT port allocations; then probe s2 against a
                    // single target to verify cross-socket delta cleanly without burning 5 extra
                    // NAT ports.
                    let mut batch_res =
                        probe_stun_batch_ordered(s1.as_ref(), &targets, DEFAULT_STUN_DELAYS_MS)
                            .await;
                    let s2_res = if let Some(ref sock2) = s2 {
                        let first_t = batch_res
                            .first()
                            .map(|e| e.target)
                            .or_else(|| targets.first().copied());
                        let second_t = first_t.and_then(|ft| {
                            batch_res
                                .iter()
                                .map(|e| e.target)
                                .chain(targets.iter().copied())
                                .find(|t| t.ip() != ft.ip())
                        });
                        let s1_has_port_change = batch_res
                            .first()
                            .is_some_and(|f| batch_res.iter().any(|e| e.mapped.port() != f.mapped.port()));
                        if let Some(t1) = first_t {
                            let m1 = probe_binding(sock2.as_ref(), t1, &[120, 220]).await;
                            // On symmetric/dual-pool NATs, probe a 2nd distinct-IP STUN from s2
                            // so dual-pool secondary clusters get a 2nd sample and compute delta != 0.
                            if s1_has_port_change {
                                if let Some(t2) = second_t {
                                    if let Some(m2) = probe_binding(sock2.as_ref(), t2, &[120, 200]).await {
                                        let next_seq = batch_res
                                            .iter()
                                            .map(|e| e.send_seq)
                                            .max()
                                            .unwrap_or(0)
                                            .saturating_add(1);
                                        let next_idx = batch_res.len();
                                        batch_res.push(StunBatchEntry {
                                            target_idx: next_idx,
                                            target: t2,
                                            mapped: m2,
                                            send_seq: next_seq,
                                        });
                                    }
                                }
                            }
                            m1
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    (idx, s1, iface, local, batch_res, s2_res)
                });
            }
            type V4ProbeCandidate = (
                usize,
                Arc<dyn UdpSocketLike>,
                V4IfaceAddr,
                SocketAddr,
                Vec<StunBatchEntry>,
                Option<SocketAddr>,
            );
            let mut best_ok: Option<V4ProbeCandidate> = None;
            let mut fallback: Option<V4ProbeCandidate> = None;
            let mut done = vec![false; total_v4];
            loop {
                match tokio::time::timeout_at(deadline, set.join_next()).await {
                    Ok(Some(res)) => {
                        if let Ok((idx, s1, iface, local, batch_res, s2_res)) = res {
                            if idx < done.len() {
                                done[idx] = true;
                            }
                            if !batch_res.is_empty() {
                                if best_ok.as_ref().is_none_or(|(best_idx, ..)| idx < *best_idx) {
                                    best_ok = Some((idx, s1, iface, local, batch_res, s2_res));
                                }
                                if let Some((best_idx, ..)) = best_ok.as_ref() {
                                    if done[..*best_idx].iter().all(|&d| d) {
                                        set.abort_all();
                                        break;
                                    }
                                }
                            } else if fallback
                                .as_ref()
                                .is_none_or(|(best_idx, ..)| idx < *best_idx)
                            {
                                fallback = Some((idx, s1, iface, local, batch_res, s2_res));
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(_) => {
                        set.abort_all();
                        break;
                    }
                }
            }
            // If every physical NIC failed STUN (e.g. active internet is via a campus/corporate
            // VPN, hotspot, TUN, or virtual/VM adapter while a LAN-only/WSL adapter stayed in
            // `v4_ifaces`), fall back to an OS-routed unbound socket (`0.0.0.0:0`, `if_index=0`)
            // so we still obtain reflexive candidates without leaking normal physical-NIC users.
            let fallback_budget = deadline.saturating_duration_since(tokio::time::Instant::now());
            if best_ok.is_none()
                && !fallback_budget.is_zero()
                && !stun_targets.is_empty()
                && !v4_ifaces.iter().any(|i| i.ip.is_unspecified())
            {
                let os_iface = V4IfaceAddr {
                    name: "default".into(),
                    ip: Ipv4Addr::UNSPECIFIED,
                    if_index: 0,
                    netmask: None,
                };
                if let Ok(os_s1) = factory.bind_v4(Ipv4Addr::UNSPECIFIED, 0, 0) {
                    if let Ok(os_local) = os_s1.local_addr() {
                        let os_s2 = factory.bind_v4(Ipv4Addr::UNSPECIFIED, 0, 0).ok();
                        let os_probe = async {
                            let os_batch = probe_stun_batch_ordered(
                                os_s1.as_ref(),
                                &stun_targets,
                                DEFAULT_STUN_DELAYS_MS,
                            )
                            .await;
                            let os_s2_res = if let Some(ref sock2) = os_s2 {
                                let s2_target = os_batch
                                    .first()
                                    .map(|e| e.target)
                                    .or_else(|| stun_targets.first().copied());
                                if let Some(target) = s2_target {
                                    probe_binding(sock2.as_ref(), target, &[120, 220]).await
                                } else {
                                    None
                                }
                            } else {
                                None
                            };
                            (os_batch, os_s2_res)
                        };
                        if let Ok((os_batch, os_s2_res)) =
                            tokio::time::timeout(fallback_budget, os_probe).await
                        {
                            if !os_batch.is_empty() {
                                best_ok = Some((
                                    total_v4,
                                    os_s1,
                                    os_iface,
                                    os_local,
                                    os_batch,
                                    os_s2_res,
                                ));
                            }
                        }
                    }
                }
            }
            if let Some((_, s1, iface, local, batch_res, s2_res)) = best_ok.or(fallback) {
                chosen_v4 = Some((s1, iface, local, batch_res, s2_res));
            }
        }
        chosen_v4.or_else(|| {
            fallback_prebound_v4.map(|(s1, iface, local)| (s1, iface, local, Vec::new(), None))
        })
    };

    // Concurrent fan-out IPv6 STUN reachability probing across candidate IPv6 addresses.
    let v6_probe_fut = async {
        let mut chosen_v6: Option<(
            Arc<dyn UdpSocketLike>,
            V6IfaceAddr,
            SocketAddr,
            Option<SocketAddr>,
        )> = None;
        if !stun_v6_targets.is_empty() {
            let stun6_list = Arc::new(stun_v6_targets);
            let mut set = tokio::task::JoinSet::new();
            let mut spawned_v6 = 0usize;
            for v6_iface in &v6_ifaces {
                if let Ok(sock) = factory.bind_v6(v6_iface.ip, 0, v6_iface.if_index) {
                    if let Ok(local) = sock.local_addr() {
                        let idx = spawned_v6;
                        spawned_v6 += 1;
                        let iface_c = v6_iface.clone();
                        let targets_c = stun6_list.clone();
                        set.spawn(async move {
                            let mut mapped = None;
                            for (t_i, &stun6) in targets_c.iter().enumerate() {
                                let delays: &[u64] = if t_i == 0 { &[180, 300] } else { &[180, 260] };
                                if let Some(hit) = probe_binding(sock.as_ref(), stun6, delays).await {
                                    mapped = Some(hit);
                                    break;
                                }
                            }
                            (idx, sock, iface_c, local, mapped)
                        });
                    }
                }
            }
            let mut best_ok: Option<(
                usize,
                Arc<dyn UdpSocketLike>,
                V6IfaceAddr,
                SocketAddr,
                Option<SocketAddr>,
            )> = None;
            let mut fallback_v6: Option<(
                usize,
                Arc<dyn UdpSocketLike>,
                V6IfaceAddr,
                SocketAddr,
            )> = None;
            let mut done = vec![false; spawned_v6];
            loop {
                match tokio::time::timeout_at(deadline, set.join_next()).await {
                    Ok(Some(res)) => {
                        if let Ok((idx, sock, iface, local, mapped)) = res {
                            if idx < done.len() {
                                done[idx] = true;
                            }
                            if mapped.is_some() {
                                if best_ok.as_ref().is_none_or(|(best_idx, ..)| idx < *best_idx) {
                                    best_ok = Some((idx, sock, iface, local, mapped));
                                }
                                if let Some((best_idx, ..)) = best_ok.as_ref() {
                                    if done[..*best_idx].iter().all(|&d| d) {
                                        set.abort_all();
                                        break;
                                    }
                                }
                            } else if fallback_v6
                                .as_ref()
                                .is_none_or(|(best_idx, ..)| idx < *best_idx)
                                && matches!(local.ip(), IpAddr::V6(ip) if crate::net_iface::is_global_ipv6(ip))
                            {
                                fallback_v6 = Some((idx, sock, iface, local));
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(_) => {
                        set.abort_all();
                        break;
                    }
                }
            }
            if let Some((_, sock, iface, local, mapped)) = best_ok {
                chosen_v6 = Some((sock, iface, local, mapped));
            } else if let Some((_, sock, iface, local)) = fallback_v6 {
                chosen_v6 = Some((sock, iface, local, None));
            }
        } else {
            for v6_iface in &v6_ifaces {
                if let Ok(sock) = factory.bind_v6(v6_iface.ip, 0, v6_iface.if_index) {
                    if let Ok(local) = sock.local_addr() {
                        if matches!(local.ip(), IpAddr::V6(ip) if crate::net_iface::is_global_ipv6(ip))
                        {
                            chosen_v6 = Some((sock, v6_iface.clone(), local, None));
                            break;
                        }
                    }
                }
            }
        }
        chosen_v6
    };

    let (chosen_v4, chosen_v6) = tokio::join!(v4_probe_fut, v6_probe_fut);
    let selected_local = chosen_v4.as_ref().map(|(_, _, local, _, _)| *local);
    let mut lan_v4: Vec<SocketAddr> = Vec::new();
    let mut seen_lan_ips: HashSet<IpAddr> = HashSet::new();
    let mut extra_v4_socks: Vec<(Arc<dyn UdpSocketLike>, SocketAddr)> = Vec::new();
    if let Some(local) = selected_local {
        if !local.ip().is_unspecified() && crate::net_iface::usable(local.ip()) {
            seen_lan_ips.insert(local.ip());
            lan_v4.push(local);
        }
    }
    for iface in &v4_ifaces {
        if extra_v4_socks.len() >= 4 {
            break;
        }
        let ip = IpAddr::V4(iface.ip);
        if iface.ip.is_unspecified()
            || !crate::net_iface::usable(ip)
            || !seen_lan_ips.insert(ip)
        {
            continue;
        }
        if let Ok(sock) = factory.bind_v4(iface.ip, 0, iface.if_index) {
            if let Ok(local) = sock.local_addr() {
                if !local.ip().is_unspecified() {
                    lan_v4.push(local);
                    extra_v4_socks.push((sock, local));
                }
            }
        }
    }
    if mapped_local != selected_local {
        upnp_rx = None;
        if let Some(local) = selected_local {
            if let IpAddr::V4(lip) = local.ip() {
                if !lip.is_unspecified() && local.port() != 0 {
                    let (tx, rx) = oneshot::channel();
                    let f_clone = factory.clone();
                    let lport = local.port();
                    tokio::spawn(async move {
                        let _ = tx.send(try_map_port(f_clone.as_ref(), lip, lport).await);
                    });
                    upnp_rx = Some(rx);
                }
            }
        }
    }

    // Give UPnP a short 60ms inline budget; if still pending, let punch loop trickle it asynchronously.
    let mut v4_upnp: Option<UpnpLease> = None;
    let mut pending_upnp: Option<oneshot::Receiver<Option<UpnpLease>>> = None;
    if let Some(mut rx) = upnp_rx {
        match rx.try_recv() {
            Ok(lease) => v4_upnp = lease,
            Err(oneshot::error::TryRecvError::Empty) => {
                let upnp_wait = deadline
                    .saturating_duration_since(tokio::time::Instant::now())
                    .min(Duration::from_millis(15));
                if upnp_wait.is_zero() {
                    pending_upnp = Some(rx);
                } else {
                    match tokio::time::timeout(upnp_wait, &mut rx).await {
                        Ok(Ok(lease)) => v4_upnp = lease,
                        Ok(Err(_)) => {}
                        Err(_) => pending_upnp = Some(rx),
                    }
                }
            }
            Err(oneshot::error::TryRecvError::Closed) => {}
        }
    }

    let mut first_replied_stun: Option<SocketAddr> = None;
    let mut v4_samples: usize = 0;
    let mut v4_s2_mapped: Option<SocketAddr> = None;
    let mut v4_egress_stun_ips: HashMap<IpAddr, HashSet<IpAddr>> = HashMap::new();
    let (
        v4_sock,
        v4_iface,
        v4_local,
        v4_srflx,
        v4_observed_ordered,
        v4_kind,
        v4_delta,
        v4_port_hint,
        v4_anchor,
        v4_egress,
        v4_secondary_pools,
    ) = if let Some((sock, iface, local, batch, s2_mapped)) = chosen_v4 {
        v4_s2_mapped = s2_mapped;
        let mut observed: Vec<SocketAddr> = Vec::with_capacity(batch.len());
        let mut target_mapped_pairs: Vec<(SocketAddr, SocketAddr)> =
            Vec::with_capacity(batch.len());
        let mut replied_stun_ips: HashSet<IpAddr> = HashSet::new();
        // `batch` is already sorted by actual outbound `send_seq` so packet-loss
        // retransmissions never invert NAT port allocation order.
        for entry in batch {
            observed.push(entry.mapped);
            if first_replied_stun.is_none() {
                first_replied_stun = Some(entry.target);
            }
            replied_stun_ips.insert(entry.target.ip());
            v4_egress_stun_ips
                .entry(entry.mapped.ip())
                .or_default()
                .insert(entry.target.ip());
            target_mapped_pairs.push((entry.target, entry.mapped));
        }
        v4_samples = observed.len();
        let has_multi_ip_stun = replied_stun_ips.len() >= 2;
        let (kind, delta, hint) = classify_v4_nat_with_distinct_ips(
            local,
            &observed,
            s2_mapped,
            v4_upnp.as_ref(),
            has_multi_ip_stun,
        );
        let egress = if kind == NatKind::MultiWan {
            classify_v4_egress_profiles(local, &target_mapped_pairs, s2_mapped)
        } else {
            Vec::new()
        };
        let anchor = if kind == NatKind::MultiWan {
            egress
                .first()
                .map(|e| e.anchor)
                .or_else(|| compute_v4_anchor(kind, delta, &observed, s2_mapped, v4_upnp.as_ref()))
        } else {
            compute_v4_anchor(kind, delta, &observed, s2_mapped, v4_upnp.as_ref())
        };
        let secondary_pools = if kind == NatKind::MultiWan {
            compute_multiwan_secondary_pools(&observed, s2_mapped, &egress)
        } else if kind.is_symmetric() {
            compute_secondary_pools(&observed, s2_mapped, anchor)
        } else {
            Vec::new()
        };
        let mut unique_srflx = Vec::new();
        let mut seen = HashSet::new();
        if let Some(ref u) = v4_upnp {
            if seen.insert(u.external) {
                unique_srflx.push(u.external);
            }
        }
        if kind == NatKind::MultiWan {
            // Place one representative anchor per unique egress IP first so secondary WAN
            // IPs are never pushed behind duplicate ports from the primary WAN IP.
            for e in &egress {
                if seen.insert(e.anchor) {
                    unique_srflx.push(e.anchor);
                }
            }
        } else if kind.is_symmetric() {
            if let Some(a) = anchor {
                if seen.insert(a) {
                    unique_srflx.push(a);
                }
            }
            for sec in &secondary_pools {
                if seen.insert(sec.anchor) {
                    unique_srflx.push(sec.anchor);
                }
            }
        }
        let observed_ordered = observed.clone();
        for addr in observed {
            if seen.insert(addr) {
                unique_srflx.push(addr);
            }
        }
        if kind == NatKind::MultiWan {
            if let Some(s2) = s2_mapped {
                if !unique_srflx.iter().any(|a| a.ip() == s2.ip()) && seen.insert(s2) {
                    unique_srflx.push(s2);
                }
            }
        }
        (
            Some(sock),
            Some(iface),
            Some(local),
            unique_srflx,
            observed_ordered,
            kind,
            delta,
            hint,
            anchor,
            egress,
            secondary_pools,
        )
    } else {
        (
            None,
            None,
            None,
            Vec::new(),
            Vec::new(),
            NatKind::Unknown,
            0,
            PortPoolHint::Full,
            None,
            Vec::new(),
            Vec::new(),
        )
    };

    let (v6_sock, v6_iface, v6_local, v6_srflx) = match chosen_v6 {
        Some((s, iface, local, srflx)) => (Some(s), Some(iface), Some(local), srflx),
        None => (None, None, None, None),
    };

    let v6_reachable = v6_srflx.is_some();
    let upnp_mapped = v4_upnp.is_some();

    let primary_stun_v4 = first_replied_stun.or_else(|| stun_targets.first().copied());
    let secondary_stun_v4 = primary_stun_v4.and_then(|p| {
        stun_targets
            .iter()
            .copied()
            .find(|t| t.ip() != p.ip())
    });

    ProbeResult {
        profile: NatProfile {
            v4_kind,
            v4_delta: delta_or_zero(v4_kind, v4_delta),
            v4_port_hint,
            v6_reachable,
            upnp_mapped,
            v4_anchor,
            v4_egress,
            v4_secondary_pools,
        },
        v4_sock,
        v4_iface,
        v4_local,
        v4_srflx,
        v4_upnp,
        pending_upnp,
        v6_sock,
        v6_iface,
        v6_local,
        v6_srflx,
        lan_v4,
        extra_v4_socks,
        primary_stun_v4,
        secondary_stun_v4,
        v4_observed_ordered,
        v4_samples,
        v4_s2_mapped,
        v4_egress_stun_ips,
    }
}

fn wrap_aware_max_port(samples: &[SocketAddr]) -> Option<SocketAddr> {
    let first = *samples.first()?;
    let mut best = first;
    let mut best_off: i64 = 0;
    let mut cur_off: i64 = 0;
    let mut prev_port = first.port();
    for &cand in samples.iter().skip(1) {
        cur_off += signed_port_diff(prev_port, cand.port()) as i64;
        prev_port = cand.port();
        if cur_off > best_off {
            best_off = cur_off;
            best = cand;
        }
    }
    Some(best)
}

fn wrap_aware_min_port(samples: &[SocketAddr]) -> Option<SocketAddr> {
    let first = *samples.first()?;
    let mut best = first;
    let mut best_off: i64 = 0;
    let mut cur_off: i64 = 0;
    let mut prev_port = first.port();
    for &cand in samples.iter().skip(1) {
        cur_off += signed_port_diff(prev_port, cand.port()) as i64;
        prev_port = cand.port();
        if cur_off < best_off {
            best_off = cur_off;
            best = cand;
        }
    }
    Some(best)
}

pub(crate) fn compute_v4_anchor(
    kind: NatKind,
    delta: i16,
    observed: &[SocketAddr],
    s2_mapped: Option<SocketAddr>,
    upnp: Option<&UpnpLease>,
) -> Option<SocketAddr> {
    if let Some(u) = upnp {
        return Some(u.external);
    }
    match kind {
        NatKind::SymPortPreserve => {
            let shifted: Vec<SocketAddr> = observed.iter().skip(1).copied().collect();
            let picked = if delta < 0 {
                wrap_aware_min_port(&shifted)
            } else {
                wrap_aware_max_port(&shifted)
            };
            picked.or_else(|| observed.first().copied())
        }
        NatKind::SymEasyInc => {
            let mut all_samples = observed.to_vec();
            if let Some(s2) = s2_mapped {
                all_samples.push(s2);
            }
            if let Some(primary) = extract_sequential_clusters(&all_samples)
                .into_iter()
                .find(|c| c.kind == NatKind::SymEasyInc)
            {
                return Some(primary.anchor);
            }
            wrap_aware_max_port(&all_samples)
        }
        NatKind::SymEasyDec => {
            let mut all_samples = observed.to_vec();
            if let Some(s2) = s2_mapped {
                all_samples.push(s2);
            }
            if let Some(primary) = extract_sequential_clusters(&all_samples)
                .into_iter()
                .find(|c| c.kind == NatKind::SymEasyDec)
            {
                return Some(primary.anchor);
            }
            wrap_aware_min_port(&all_samples)
        }
        _ => observed.first().copied(),
    }
}

/// Extracts up to 3 secondary port-pool anchors (from non-primary sequential clusters
/// and far-away singleton pool samples) so peers can target both pools of a dual-pool
/// symmetric NAT gateway without starving the secondary pool.
/// Computes per-egress secondary port pools for `NatKind::MultiWan` hosts so each
/// public egress IP preserves its own dual-pool CGNAT anchors without cross-IP pollution.
pub fn compute_multiwan_secondary_pools(
    observed: &[SocketAddr],
    s2_mapped: Option<SocketAddr>,
    egress: &[EgressNatProfile],
) -> Vec<SecondaryPoolAnchor> {
    let mut out = Vec::new();
    for e in egress {
        if !e.kind.is_symmetric() {
            continue;
        }
        let ip_obs: Vec<SocketAddr> = observed
            .iter()
            .copied()
            .filter(|a| a.ip() == e.ip)
            .collect();
        let s2_for_ip = s2_mapped.filter(|a| a.ip() == e.ip);
        for sec in compute_secondary_pools(&ip_obs, s2_for_ip, Some(e.anchor)) {
            if !out.iter().any(|existing: &SecondaryPoolAnchor| {
                existing.anchor == sec.anchor
            }) {
                out.push(sec);
                if out.len() >= 4 {
                    return out;
                }
            }
        }
    }
    out
}

pub fn compute_secondary_pools(
    observed: &[SocketAddr],
    s2_mapped: Option<SocketAddr>,
    primary_anchor: Option<SocketAddr>,
) -> Vec<SecondaryPoolAnchor> {
    let mut all_samples = observed.to_vec();
    if let Some(s2) = s2_mapped {
        all_samples.push(s2);
    }
    if all_samples.len() < 2 {
        return Vec::new();
    }
    let clusters = extract_sequential_clusters(&all_samples);
    let mut out: Vec<SecondaryPoolAnchor> = Vec::new();
    let mut covered: Vec<(IpAddr, u16, i16)> = Vec::new();
    let primary_delta = clusters.first().map(|c| c.delta).unwrap_or(0);
    if let Some(pa) = primary_anchor {
        covered.push((pa.ip(), pa.port(), primary_delta));
    }
    if let Some(primary) = clusters.first() {
        for m in &primary.members {
            covered.push((m.ip(), m.port(), primary.delta));
        }
    }
    for sec in clusters.into_iter().skip(1) {
        let overlaps_same_dir = covered.iter().any(|&(ip, p, d)| {
            ip == sec.anchor.ip()
                && signed_port_diff(p, sec.anchor.port()).abs() <= 128
                && (d == 0 || sec.delta == 0 || d.signum() == sec.delta.signum())
        });
        if !overlaps_same_dir {
            covered.push((sec.anchor.ip(), sec.anchor.port(), sec.delta));
            for m in &sec.members {
                covered.push((m.ip(), m.port(), sec.delta));
            }
            out.push(SecondaryPoolAnchor {
                anchor: sec.anchor,
                delta: sec.delta,
            });
            if out.len() >= 3 {
                return out;
            }
        }
    }
    // Include far-away singleton samples (e.g. a 3+1 dual-pool split where the secondary pool
    // only received 1 STUN sample) with delta = 0 so peers still probe its neighborhood.
    for sample in all_samples {
        if covered
            .iter()
            .all(|&(ip, p, _)| ip != sample.ip() || signed_port_diff(p, sample.port()).abs() > 128)
        {
            covered.push((sample.ip(), sample.port(), 0));
            out.push(SecondaryPoolAnchor {
                anchor: sample,
                delta: 0,
            });
            if out.len() >= 3 {
                break;
            }
        }
    }
    out
}

fn delta_or_zero(kind: NatKind, delta: i16) -> i16 {
    if kind.is_easy_sym() {
        delta
    } else {
        0
    }
}

pub fn classify_v4_nat(
    local: SocketAddr,
    observed: &[SocketAddr],
    s2_mapped: Option<SocketAddr>,
    upnp: Option<&UpnpLease>,
) -> (NatKind, i16, PortPoolHint) {
    classify_v4_nat_with_distinct_ips(local, observed, s2_mapped, upnp, true)
}

pub fn classify_v4_egress_profiles(
    local: SocketAddr,
    target_mapped_pairs: &[(SocketAddr, SocketAddr)],
    s2_mapped: Option<SocketAddr>,
) -> Vec<EgressNatProfile> {
    let mut order: Vec<IpAddr> = Vec::new();
    let mut buckets: HashMap<IpAddr, (Vec<SocketAddr>, HashSet<IpAddr>)> = HashMap::new();
    for &(target, mapped) in target_mapped_pairs {
        let entry = buckets.entry(mapped.ip()).or_insert_with(|| {
            order.push(mapped.ip());
            (Vec::new(), HashSet::new())
        });
        entry.0.push(mapped);
        entry.1.insert(target.ip());
    }
    classify_v4_egress_profiles_inner(local, order, buckets, s2_mapped)
}

fn classify_v4_egress_profiles_inner(
    local: SocketAddr,
    mut order: Vec<IpAddr>,
    mut buckets: HashMap<IpAddr, (Vec<SocketAddr>, HashSet<IpAddr>)>,
    s2_mapped: Option<SocketAddr>,
) -> Vec<EgressNatProfile> {
    if let Some(s2) = s2_mapped {
        if !buckets.contains_key(&s2.ip()) {
            order.push(s2.ip());
            buckets.insert(s2.ip(), (vec![s2], HashSet::new()));
        }
    }
    let s2_ip = s2_mapped.map(|a| a.ip());
    let mut ranked: Vec<(usize, IpAddr)> = order.into_iter().enumerate().collect();
    ranked.sort_by(|&(idx_a, ip_a), &(idx_b, ip_b)| {
        let s2_a = s2_ip == Some(ip_a);
        let s2_b = s2_ip == Some(ip_b);
        let samples_a = buckets.get(&ip_a).map_or(0, |(obs, _)| obs.len());
        let samples_b = buckets.get(&ip_b).map_or(0, |(obs, _)| obs.len());
        s2_b.cmp(&s2_a)
            .then_with(|| samples_b.cmp(&samples_a))
            .then_with(|| idx_a.cmp(&idx_b))
    });
    let mut out = Vec::new();
    for (_, ip) in ranked.into_iter().take(4) {
        let Some((ip_obs, stun_ips)) = buckets.remove(&ip) else {
            continue;
        };
        let s2_for_ip = s2_mapped.filter(|a| a.ip() == ip);
        let (ip_kind, ip_delta, _) = classify_v4_nat_with_distinct_ips(
            local,
            &ip_obs,
            s2_for_ip,
            None,
            stun_ips.len() >= 2,
        );
        let Some(anchor) = compute_v4_anchor(ip_kind, ip_delta, &ip_obs, s2_for_ip, None)
            .or_else(|| ip_obs.first().copied())
        else {
            continue;
        };
        let samples = ip_obs.len().min(u8::MAX as usize) as u8;
        out.push(EgressNatProfile {
            ip,
            kind: ip_kind,
            delta: delta_or_zero(ip_kind, ip_delta),
            anchor,
            samples,
        });
    }
    out
}

pub(crate) fn classify_v4_nat_with_distinct_ips(
    local: SocketAddr,
    observed: &[SocketAddr],
    s2_mapped: Option<SocketAddr>,
    upnp: Option<&UpnpLease>,
    has_multi_ip_stun: bool,
) -> (NatKind, i16, PortPoolHint) {
    let mut all_samples = observed.to_vec();
    if let Some(s2) = s2_mapped {
        all_samples.push(s2);
    }
    let hint = infer_port_pool(&all_samples);

    if upnp.is_some() {
        return (NatKind::Open, 0, hint);
    }
    let Some(&p1) = observed.first() else {
        return (NatKind::Unknown, 0, hint);
    };
    if p1.ip() == local.ip() {
        return (NatKind::Open, 0, hint);
    }

    let mut unique_ips: HashSet<IpAddr> = observed.iter().map(SocketAddr::ip).collect();
    if let Some(s2) = s2_mapped {
        unique_ips.insert(s2.ip());
    }
    if unique_ips.len() > 1 {
        return (NatKind::MultiWan, 0, hint);
    }

    if observed.len() >= 2 && observed.iter().all(|a| a.port() == p1.port()) {
        // Require consistent mapped ports across at least 2 distinct STUN server IPs
        // before classifying as Cone, so Address-Dependent Mapping NAT is never misclassified.
        if has_multi_ip_stun {
            return (NatKind::Cone, 0, hint);
        }
        return (NatKind::Unknown, 0, hint);
    }
    if observed.len() < 2 {
        return (NatKind::Unknown, 0, hint);
    }

    let p2 = observed[1];
    let p3 = observed.get(2).copied();

    // Port-preserving symmetric NAT: first destination preserves local port, subsequent vary.
    // Require p3 or s2_mapped to verify post-collision port proximity so 2-sample random
    // SymHard NATs are never misclassified as SymPortPreserve.
    if p1.port() == local.port() && p2.port() != p1.port() {
        let post_diff = p3
            .or(s2_mapped)
            .map(|x| signed_port_diff(p2.port(), x.port()));
        match post_diff {
            Some(d) if (1..=64).contains(&d) || (-64..=-1).contains(&d) => {
                let shifted_hint = infer_port_pool(&observed[1..]);
                return (NatKind::SymPortPreserve, d as i16, shifted_hint);
            }
            Some(_) => {
                if all_samples.len() <= 3 {
                    return (NatKind::SymHard, 0, hint);
                }
            }
            None => {}
        }
    }

    let d12 = signed_port_diff(p1.port(), p2.port());
    let d23 = p3.map(|x| signed_port_diff(p2.port(), x.port()));
    let dsock = s2_mapped.map(|x| signed_port_diff(p1.port(), x.port()));

    // Address-dependent port-preserving NAT: same-IP p1/p2 preserve local port, diff-IP p3 varies.
    if p1.port() == local.port() && d12 == 0 {
        if let Some(d) = d23.filter(|&d| d != 0) {
            if (1..=64).contains(&d) || (-64..=-1).contains(&d) {
                return (NatKind::SymPortPreserve, d as i16, hint);
            }
            if let Some(ds) = dsock.filter(|&ds| (1..=64).contains(&ds) || (-64..=-1).contains(&ds))
            {
                return (NatKind::SymPortPreserve, ds as i16, hint);
            }
        }
    }

    // Feed ALL observed STUN samples (5-6 samples) + s2_mapped into the unified sequential
    // clusterer before falling back to 3-sample heuristics, and infer PortPoolHint strictly
    // from the primary sequential cluster so secondary pools cannot degrade it to Full.
    if let Some(primary) = extract_sequential_clusters(&all_samples).into_iter().next() {
        let cluster_hint = infer_port_pool(&primary.members);
        return (primary.kind, primary.delta, cluster_hint);
    }

    // Fallback for noisy single-pool sequential NAT where one step jumped into 65..=128
    // under busy campus background traffic (still respecting 2+2 tie safety).
    if (1..=64).contains(&d12) && d23.is_none_or(|d| (1..=128).contains(&d)) {
        let est = robust_pos_delta(&[
            Some(d12),
            d23.filter(|d| (1..=64).contains(d)),
            dsock.filter(|d| (1..=64).contains(d)),
        ]);
        return (NatKind::SymEasyInc, est, hint);
    }
    if (-64..=-1).contains(&d12) && d23.is_none_or(|d| (-128..=-1).contains(&d)) {
        let est = robust_neg_delta(&[
            Some(d12),
            d23.filter(|d| (-64..=-1).contains(d)),
            dsock.filter(|d| (-64..=-1).contains(d)),
        ]);
        return (NatKind::SymEasyDec, est, hint);
    }

    // Address-Dependent Mapping NAT: p1/p2 on same IP share port (d12 == 0), p3 on diff IP steps.
    if d12 == 0 {
        if let Some(d) = d23 {
            if (1..=64).contains(&d) {
                let est = robust_pos_delta(&[Some(d), dsock.filter(|x| (1..=64).contains(x))]);
                return (NatKind::SymEasyInc, est, hint);
            }
            if (-64..=-1).contains(&d) {
                let est = robust_neg_delta(&[Some(d), dsock.filter(|x| (-64..=-1).contains(x))]);
                return (NatKind::SymEasyDec, est, hint);
            }
        }
    }

    if let (Some(d2), Some(ds)) = (d23, dsock) {
        if (1..=64).contains(&d2) && (1..=64).contains(&ds) {
            return (NatKind::SymEasyInc, d2.min(ds) as i16, hint);
        }
        if (-64..=-1).contains(&d2) && (-64..=-1).contains(&ds) {
            return (NatKind::SymEasyDec, d2.max(ds) as i16, hint);
        }
    }

    (NatKind::SymHard, 0, hint)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SequentialCluster {
    kind: NatKind,
    delta: i16,
    members: Vec<SocketAddr>,
    anchor: SocketAddr,
    last_idx: usize,
}

/// Detects all sequential symmetric NAT worker pools across ALL chronological samples
/// (`observed` + `s2_mapped`), returning valid clusters ranked by `(sample_count, last_idx)`
/// descending.
///
/// Partitions chronological samples into proximity clusters (`|signed_port_diff(a, b)| <= 128`).
/// When total samples <= 4 and split into a 2+2 tie, tightens the 2-point step threshold
/// to `<= 16` to avoid SymHard false positives.
fn extract_sequential_clusters(samples: &[SocketAddr]) -> Vec<SequentialCluster> {
    if samples.len() < 2 {
        return Vec::new();
    }
    // Each cluster stores (chronological samples, last sample index in `samples`).
    // Enforce same-IP and directional monotonicity once a cluster has >= 2 distinct-port
    // samples so nearby opposite-sign pools (e.g. -2 and +3 within 128 ports) never merge.
    let mut clusters: Vec<(Vec<SocketAddr>, usize)> = Vec::new();
    for (idx, &addr) in samples.iter().enumerate() {
        let mut matched: Option<(usize, i32)> = None;
        for (c_idx, (members, _)) in clusters.iter().enumerate() {
            let last = match members.last() {
                Some(&m) if m.ip() == addr.ip() => m,
                _ => continue,
            };
            let diff_from_last = signed_port_diff(last.port(), addr.port());
            if diff_from_last.abs() > 128 {
                continue;
            }
            // Check established cluster direction if >= 2 samples with non-zero diff exist
            let established_sign = members
                .windows(2)
                .map(|w| signed_port_diff(w[0].port(), w[1].port()))
                .find(|&d| d != 0)
                .map(|d| d.signum());
            if let Some(sign) = established_sign {
                if diff_from_last != 0 && diff_from_last.signum() != sign {
                    continue;
                }
            }
            let dist = diff_from_last.abs();
            if matched.map_or(true, |(_, best_d)| dist < best_d) {
                matched = Some((c_idx, dist));
            }
        }
        if let Some((c_idx, _)) = matched {
            clusters[c_idx].0.push(addr);
            clusters[c_idx].1 = idx;
        } else {
            clusters.push((vec![addr], idx));
        }
    }

    let is_small_two_two_tie = samples.len() <= 4
        && clusters.iter().filter(|(m, _)| m.len() == 2).count() >= 2;
    let max_step: i32 = if is_small_two_two_tie { 16 } else { 64 };

    let mut valid: Vec<SequentialCluster> = Vec::new();
    for (members, last_idx) in clusters {
        if members.len() < 2 {
            continue;
        }
        let diffs: Vec<i32> = members
            .windows(2)
            .map(|w| signed_port_diff(w[0].port(), w[1].port()))
            .filter(|&d| d != 0)
            .collect();
        if diffs.is_empty() {
            continue;
        }
        let classified = if diffs.iter().all(|&d| (1..=max_step).contains(&d)) {
            let opt: Vec<Option<i32>> = diffs.iter().copied().map(Some).collect();
            Some((NatKind::SymEasyInc, robust_pos_delta(&opt)))
        } else if diffs.iter().all(|&d| (-max_step..=-1).contains(&d)) {
            let opt: Vec<Option<i32>> = diffs.iter().copied().map(Some).collect();
            Some((NatKind::SymEasyDec, robust_neg_delta(&opt)))
        } else {
            None
        };
        let Some((kind, delta)) = classified else {
            continue;
        };
        let anchor = if kind == NatKind::SymEasyInc {
            wrap_aware_max_port(&members)
        } else {
            wrap_aware_min_port(&members)
        }
        .unwrap_or(members[members.len() - 1]);
        valid.push(SequentialCluster {
            kind,
            delta,
            members,
            anchor,
            last_idx,
        });
    }
    valid.sort_by(|a, b| {
        (b.members.len(), b.last_idx).cmp(&(a.members.len(), a.last_idx))
    });
    valid
}

fn robust_pos_delta(samples: &[Option<i32>]) -> i16 {
    // Background traffic only adds positive port steals to an incrementing NAT,
    // so the smallest positive step is the closest estimate of the true NAT delta.
    samples
        .iter()
        .flatten()
        .copied()
        .filter(|&d| d > 0)
        .min()
        .unwrap_or(1)
        .clamp(1, 64) as i16
}

fn robust_neg_delta(samples: &[Option<i32>]) -> i16 {
    samples
        .iter()
        .flatten()
        .copied()
        .filter(|&d| d < 0)
        .max()
        .unwrap_or(-1)
        .clamp(-64, -1) as i16
}

/// Computes the signed port delta from `a` to `b`, accounting for ephemeral port
/// wrap-around across 65535 <-> standard pool bases (49152, 32768, 1024).
pub(crate) fn signed_port_diff(a: u16, b: u16) -> i32 {
    let raw = b as i32 - a as i32;
    if raw.abs() <= 128 {
        return raw;
    }
    const WRAP_BASES: [i32; 3] = [49152, 32768, 1024];
    if a >= 65400 {
        for base in WRAP_BASES {
            if b as i32 >= base && (b as i32 - base) <= 128 {
                let wrapped = (65536 - a as i32) + (b as i32 - base);
                if (1..=128).contains(&wrapped) {
                    return wrapped;
                }
            }
        }
    }
    if b >= 65400 {
        for base in WRAP_BASES {
            if a as i32 >= base && (a as i32 - base) <= 128 {
                let wrapped = -((a as i32 - base) + (65536 - b as i32));
                if (-128..=-1).contains(&wrapped) {
                    return wrapped;
                }
            }
        }
    }
    raw
}

fn infer_port_pool(samples: &[SocketAddr]) -> PortPoolHint {
    if samples.is_empty() {
        return PortPoolHint::Full;
    }
    if samples.iter().all(|s| s.port() >= 49152) {
        PortPoolHint::Iana49k
    } else if samples.iter().all(|s| s.port() >= 32768) {
        PortPoolHint::High32k
    } else {
        PortPoolHint::Full
    }
}

pub async fn refresh_anchor_port(
    sock: &dyn UdpSocketLike,
    stun_server: SocketAddr,
) -> Option<SocketAddr> {
    probe_binding(sock, stun_server, &[220, 350]).await
}

/// Refreshes the NAT anchor port via `primary`, falling back to `backup` (a distinct-IP
/// STUN server) if `primary` times out so a single-server transient drop never trips the
/// conntrack blackhole circuit breaker.
pub async fn refresh_anchor_port_with_backup(
    sock: &dyn UdpSocketLike,
    primary: SocketAddr,
    backup: Option<SocketAddr>,
) -> Option<SocketAddr> {
    if let Some(mapped) = probe_binding(sock, primary, &[220, 300]).await {
        return Some(mapped);
    }
    if let Some(alt) = backup.filter(|b| b.ip() != primary.ip()) {
        return probe_binding(sock, alt, &[250]).await;
    }
    None
}

static BEST_V4_PORTS: OnceLock<Mutex<HashMap<Ipv4Addr, u16>>> = OnceLock::new();

/// Remembers the last successful local IPv4 UDP port for an interface so subsequent
/// punch/reconnect sessions can prefer reusing the same NAT mapping.
pub fn remember_best_v4_port(ip: Ipv4Addr, port: u16) {
    if ip.is_unspecified() || port == 0 {
        return;
    }
    if let Ok(mut map) = BEST_V4_PORTS.get_or_init(|| Mutex::new(HashMap::new())).lock() {
        if map.len() >= 64 && !map.contains_key(&ip) {
            map.clear();
        }
        map.insert(ip, port);
    }
}

pub fn recall_best_v4_port(ip: Ipv4Addr) -> Option<u16> {
    if ip.is_unspecified() {
        return None;
    }
    BEST_V4_PORTS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .ok()
        .and_then(|map| map.get(&ip).copied())
}

fn bind_v4_prefer_remembered(
    factory: &dyn UdpSocketFactory,
    iface: &V4IfaceAddr,
) -> Option<(Arc<dyn UdpSocketLike>, SocketAddr)> {
    if !factory.is_simulated() {
        if let Some(port) = recall_best_v4_port(iface.ip) {
            if let Ok(sock) = factory.bind_v4(iface.ip, port, iface.if_index) {
                if let Ok(local) = sock.local_addr() {
                    return Some((sock, local));
                }
            }
        }
    }
    let sock = factory.bind_v4(iface.ip, 0, iface.if_index).ok()?;
    let local = sock.local_addr().ok()?;
    Some((sock, local))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stun::probe_stun_batch;
    use crate::transport::OsSocketFactory;

    #[tokio::test]
    async fn best_v4_port_memory_reuses_free_port_and_falls_back_when_busy() {
        let lo = Ipv4Addr::LOCALHOST;
        remember_best_v4_port(lo, 0);
        assert_ne!(recall_best_v4_port(lo), Some(0));

        let factory = OsSocketFactory::new(None);
        let iface = V4IfaceAddr {
            name: "lo".to_owned(),
            ip: lo,
            if_index: 0,
            netmask: None,
        };
        let (first_sock, first_local) =
            bind_v4_prefer_remembered(&factory, &iface).expect("bind initial v4 socket");
        let port = first_local.port();
        assert_ne!(port, 0);
        remember_best_v4_port(lo, port);
        assert_eq!(recall_best_v4_port(lo), Some(port));

        // While first_sock still holds the port, binding must fall back to an ephemeral port.
        let (fallback_sock, fallback_local) =
            bind_v4_prefer_remembered(&factory, &iface).expect("fallback to ephemeral port");
        assert_ne!(fallback_local.port(), port);
        drop(fallback_sock);

        // Once released, bind_v4_prefer_remembered reuses the remembered port.
        drop(first_sock);
        let (reused_sock, reused_local) =
            bind_v4_prefer_remembered(&factory, &iface).expect("rebind remembered port");
        assert_eq!(reused_local.port(), port);
        drop(reused_sock);
    }

    #[tokio::test]
    async fn probe_nat_profile_deadline_returns_bound_socket_and_lan_candidate() {
        use crate::sim_nat::{next_sim_wan_ip, EndpointSpec, NatBehavior, SimConfig, SimInternet};

        let inet = SimInternet::new(SimConfig {
            latency_ms: 2,
            jitter_ms: 0,
            loss_rate: 1.0, // simulate completely unresponsive STUN
            seed: 202,
            ..SimConfig::default()
        });
        let ep = inet.add_endpoint(EndpointSpec {
            lan_v4: Some(Ipv4Addr::new(192, 168, 50, 12)),
            wan_v4: Some(next_sim_wan_ip()),
            nat_v4: Some(NatBehavior::PortRestrictedCone),
            v6: None,
            v6_firewall: false,
            upnp_enabled: false,
        });
        let unreachable_stun = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 1)), 3478);

        let started = std::time::Instant::now();
        let res = probe_nat_profile_with_deadline(
            ep,
            None,
            Some(vec![unreachable_stun]),
            None,
            &[],
            Duration::from_millis(40),
        )
        .await;
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_millis(500),
            "expected prompt deadline fallback, took {elapsed:?}"
        );
        assert!(res.v4_sock.is_some(), "must preserve prebound v4 socket on deadline");
        assert!(res.v4_local.is_some(), "must preserve prebound v4 local addr on deadline");
        assert!(!res.lan_v4.is_empty(), "must retain LAN candidate so Hello can be sent");
        assert_eq!(res.profile.v4_kind, NatKind::Unknown);
        assert!(DEFAULT_PROBE_NAT_DEADLINE >= Duration::from_millis(3500));
        assert!(DEFAULT_PROBE_NAT_DEADLINE <= Duration::from_millis(4500));
    }

    #[test]
    fn classify_v4_nat_detects_multi_wan_from_s2_mapped_ip() {
        let local: SocketAddr = "192.168.1.10:50000".parse().unwrap();
        let p1: SocketAddr = "198.51.100.10:40001".parse().unwrap();
        let p2: SocketAddr = "198.51.100.10:40001".parse().unwrap();
        let s2: SocketAddr = "203.0.113.20:40002".parse().unwrap();
        let (kind, _, _) = classify_v4_nat_with_distinct_ips(local, &[p1, p2], Some(s2), None, true);
        assert_eq!(kind, NatKind::MultiWan);
    }

    #[tokio::test]
    async fn probe_stun_batch_retries_attempt2_for_distinct_ip_secondary_stun() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct DelayedSecondarySock {
            primary_ip: IpAddr,
            sec_ip: IpAddr,
            sec_attempts: AtomicUsize,
            pending: tokio::sync::Mutex<Vec<(Vec<u8>, SocketAddr)>>,
        }

        #[async_trait::async_trait]
        impl UdpSocketLike for DelayedSecondarySock {
            async fn send_to(&self, buf: &[u8], target: SocketAddr) -> std::io::Result<usize> {
                if buf.len() < 20 {
                    return Ok(buf.len());
                }
                let mut txid = [0u8; 12];
                txid.copy_from_slice(&buf[8..20]);
                let should_reply = if target.ip() == self.primary_ip {
                    true
                } else if target.ip() == self.sec_ip {
                    // Only reply on the 3rd attempt (attempt_idx == 2)
                    self.sec_attempts.fetch_add(1, Ordering::SeqCst) >= 2
                } else {
                    false
                };
                if should_reply {
                    let mut resp = [0u8; 32];
                    resp[0..2].copy_from_slice(&0x0101u16.to_be_bytes());
                    resp[2..4].copy_from_slice(&12u16.to_be_bytes());
                    resp[4..8].copy_from_slice(&crate::stun::STUN_MAGIC_COOKIE);
                    resp[8..20].copy_from_slice(&txid);
                    resp[20..22].copy_from_slice(&0x0020u16.to_be_bytes());
                    resp[22..24].copy_from_slice(&8u16.to_be_bytes());
                    resp[25] = 0x01;
                    let xport = 41234u16 ^ 0x2112;
                    resp[26..28].copy_from_slice(&xport.to_be_bytes());
                    let ip = Ipv4Addr::new(198, 51, 100, 77).octets();
                    for i in 0..4 {
                        resp[28 + i] = ip[i] ^ crate::stun::STUN_MAGIC_COOKIE[i];
                    }
                    self.pending.lock().await.push((resp.to_vec(), target));
                }
                Ok(buf.len())
            }

            async fn recv_from(&self, buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)> {
                loop {
                    if let Some((pkt, src)) = self.pending.lock().await.pop() {
                        let n = pkt.len().min(buf.len());
                        buf[..n].copy_from_slice(&pkt[..n]);
                        return Ok((n, src));
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }

            fn local_addr(&self) -> std::io::Result<SocketAddr> {
                Ok("192.168.1.5:41234".parse().unwrap())
            }

            fn set_ttl_v4(&self, _ttl: u32) -> std::io::Result<()> {
                Ok(())
            }
        }

        let primary_ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 1));
        let sec_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 2));
        let sock = DelayedSecondarySock {
            primary_ip,
            sec_ip,
            sec_attempts: AtomicUsize::new(0),
            pending: tokio::sync::Mutex::new(Vec::new()),
        };
        let targets = vec![
            SocketAddr::new(primary_ip, STUN_PRIMARY_PORT),
            SocketAddr::new(primary_ip, STUN_ALT_PORT),
            SocketAddr::new(sec_ip, STUN_PRIMARY_PORT),
        ];
        let res = probe_stun_batch(&sock, &targets, &[30, 30, 60]).await;
        assert!(res[0].is_some(), "primary:3478 should reply");
        assert!(res[1].is_some(), "primary:3479 should reply");
        assert!(
            res[2].is_some(),
            "secondary distinct-IP STUN must not be abandoned before attempt 2"
        );
    }

    #[tokio::test]
    async fn probe_nat_profile_falls_back_to_os_route_when_physical_nics_fail_stun() {
        use crate::net_iface::{V4IfaceAddr, V6IfaceAddr};
        use crate::transport::{UdpSocketFactory, UdpSocketLike};

        struct DeadPhysicalSock;
        #[async_trait::async_trait]
        impl UdpSocketLike for DeadPhysicalSock {
            async fn send_to(&self, buf: &[u8], _target: SocketAddr) -> std::io::Result<usize> {
                Ok(buf.len())
            }
            async fn recv_from(&self, _buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)> {
                std::future::pending().await
            }
            fn local_addr(&self) -> std::io::Result<SocketAddr> {
                Ok("192.168.56.1:42000".parse().unwrap())
            }
            fn set_ttl_v4(&self, _ttl: u32) -> std::io::Result<()> {
                Ok(())
            }
        }

        struct WorkingOsRouteSock {
            pending: tokio::sync::Mutex<Vec<(Vec<u8>, SocketAddr)>>,
        }
        #[async_trait::async_trait]
        impl UdpSocketLike for WorkingOsRouteSock {
            async fn send_to(&self, buf: &[u8], target: SocketAddr) -> std::io::Result<usize> {
                if buf.len() >= 20 {
                    let mut resp = [0u8; 32];
                    resp[0..2].copy_from_slice(&0x0101u16.to_be_bytes());
                    resp[2..4].copy_from_slice(&12u16.to_be_bytes());
                    resp[4..8].copy_from_slice(&crate::stun::STUN_MAGIC_COOKIE);
                    resp[8..20].copy_from_slice(&buf[8..20]);
                    resp[20..22].copy_from_slice(&0x0020u16.to_be_bytes());
                    resp[22..24].copy_from_slice(&8u16.to_be_bytes());
                    resp[25] = 0x01;
                    let xport = 51234u16 ^ 0x2112;
                    resp[26..28].copy_from_slice(&xport.to_be_bytes());
                    let ip = Ipv4Addr::new(198, 51, 100, 88).octets();
                    for i in 0..4 {
                        resp[28 + i] = ip[i] ^ crate::stun::STUN_MAGIC_COOKIE[i];
                    }
                    self.pending.lock().await.push((resp.to_vec(), target));
                }
                Ok(buf.len())
            }
            async fn recv_from(&self, buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)> {
                loop {
                    if let Some((pkt, src)) = self.pending.lock().await.pop() {
                        let n = pkt.len().min(buf.len());
                        buf[..n].copy_from_slice(&pkt[..n]);
                        return Ok((n, src));
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
            fn local_addr(&self) -> std::io::Result<SocketAddr> {
                Ok("0.0.0.0:51234".parse().unwrap())
            }
            fn set_ttl_v4(&self, _ttl: u32) -> std::io::Result<()> {
                Ok(())
            }
        }

        struct FallbackFactory;
        impl UdpSocketFactory for FallbackFactory {
            fn bind_v4(
                &self,
                ip: Ipv4Addr,
                _port: u16,
                _if_index: u32,
            ) -> std::io::Result<Arc<dyn UdpSocketLike>> {
                if ip.is_unspecified() {
                    Ok(Arc::new(WorkingOsRouteSock {
                        pending: tokio::sync::Mutex::new(Vec::new()),
                    }))
                } else {
                    Ok(Arc::new(DeadPhysicalSock))
                }
            }
            fn bind_v6(
                &self,
                _ip: std::net::Ipv6Addr,
                _port: u16,
                _if_index: u32,
            ) -> std::io::Result<Arc<dyn UdpSocketLike>> {
                Err(std::io::Error::other("no v6"))
            }
            fn bind_ephemeral_v4_many(
                &self,
                _ip: Ipv4Addr,
                _count: usize,
                _if_index: u32,
            ) -> Vec<Arc<dyn UdpSocketLike>> {
                Vec::new()
            }
            fn local_v4_ifaces(&self) -> Vec<V4IfaceAddr> {
                vec![V4IfaceAddr {
                    name: "vEthernet (WSL)".into(),
                    ip: Ipv4Addr::new(192, 168, 56, 1),
                    if_index: 9,
                    netmask: Some(Ipv4Addr::new(255, 255, 255, 0)),
                }]
            }
            fn local_v6_ifaces(&self) -> Vec<V6IfaceAddr> {
                Vec::new()
            }
            fn default_gateway_v4(&self) -> Option<Ipv4Addr> {
                None
            }
            fn is_simulated(&self) -> bool {
                true
            }
        }

        let targets = vec![
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 1)), STUN_PRIMARY_PORT),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 2)), STUN_PRIMARY_PORT),
        ];
        let probe = probe_nat_profile_with_deadline(
            Arc::new(FallbackFactory),
            None,
            Some(targets),
            None,
            &[],
            Duration::from_millis(2500),
        )
        .await;
        assert_eq!(probe.profile.v4_kind, NatKind::Cone);
        assert_eq!(
            probe.v4_srflx.first().copied(),
            Some("198.51.100.88:51234".parse().unwrap())
        );
        assert_eq!(
            probe.v4_iface.as_ref().map(|i| i.ip),
            Some(Ipv4Addr::UNSPECIFIED)
        );
    }

    #[test]
    fn reclassify_with_extra_sample_upgrades_unknown_to_cone_or_sym_easy() {
        let local: SocketAddr = "192.168.1.10:50000".parse().unwrap();
        let mut cone_probe = ProbeResult {
            profile: NatProfile {
                v4_kind: NatKind::Unknown,
                v4_delta: 0,
                v4_port_hint: PortPoolHint::Full,
                v6_reachable: false,
                upnp_mapped: false,
                v4_anchor: None,
                v4_egress: Vec::new(),
                v4_secondary_pools: Vec::new(),
            },
            v4_sock: None,
            v4_iface: None,
            v4_local: Some(local),
            v4_srflx: vec!["203.0.113.5:50000".parse().unwrap()],
            v4_upnp: None,
            pending_upnp: None,
            v6_sock: None,
            v6_iface: None,
            v6_local: None,
            v6_srflx: None,
            lan_v4: vec![local],
            extra_v4_socks: Vec::new(),
            primary_stun_v4: None,
            secondary_stun_v4: None,
            v4_observed_ordered: Vec::new(),
            v4_samples: 1,
            v4_s2_mapped: None,
            v4_egress_stun_ips: HashMap::new(),
        };
        cone_probe.reclassify_with_extra_sample("203.0.113.5:50000".parse().unwrap(), true);
        assert_eq!(cone_probe.v4_samples, 2);
        assert_eq!(cone_probe.profile.v4_kind, NatKind::Cone);

        let mut sym_probe = ProbeResult {
            profile: NatProfile {
                v4_kind: NatKind::Unknown,
                v4_delta: 0,
                v4_port_hint: PortPoolHint::Full,
                v6_reachable: false,
                upnp_mapped: false,
                v4_anchor: None,
                v4_egress: Vec::new(),
                v4_secondary_pools: Vec::new(),
            },
            v4_sock: None,
            v4_iface: None,
            v4_local: Some(local),
            v4_srflx: vec!["203.0.113.5:41000".parse().unwrap()],
            v4_upnp: None,
            pending_upnp: None,
            v6_sock: None,
            v6_iface: None,
            v6_local: None,
            v6_srflx: None,
            lan_v4: vec![local],
            extra_v4_socks: Vec::new(),
            primary_stun_v4: None,
            secondary_stun_v4: None,
            v4_observed_ordered: Vec::new(),
            v4_samples: 1,
            v4_s2_mapped: None,
            v4_egress_stun_ips: HashMap::new(),
        };
        sym_probe.reclassify_with_extra_sample("203.0.113.5:41001".parse().unwrap(), true);
        assert_eq!(sym_probe.v4_samples, 2);
        assert_eq!(sym_probe.profile.v4_kind, NatKind::SymEasyInc);
        assert_eq!(sym_probe.profile.v4_delta, 1);
    }

    #[test]
    fn incremental_reclassify_tracks_distinct_stun_ips_per_egress() {
        let local: SocketAddr = "192.168.1.10:50000".parse().unwrap();
        let ip1: IpAddr = "198.51.100.1".parse().unwrap();
        let ip2: IpAddr = "203.0.113.2".parse().unwrap();
        let stun_a: IpAddr = "192.0.2.10".parse().unwrap();
        let stun_b: IpAddr = "192.0.2.20".parse().unwrap();

        let mut egress_stun_ips = HashMap::new();
        egress_stun_ips.insert(ip1, HashSet::from([stun_a]));
        egress_stun_ips.insert(ip2, HashSet::from([stun_b]));

        let mut probe = ProbeResult {
            profile: NatProfile {
                v4_kind: NatKind::MultiWan,
                v4_delta: 0,
                v4_port_hint: PortPoolHint::Full,
                v6_reachable: false,
                upnp_mapped: false,
                v4_anchor: Some(SocketAddr::new(ip1, 40000)),
                v4_egress: vec![
                    EgressNatProfile {
                        ip: ip1,
                        kind: NatKind::Unknown,
                        delta: 0,
                        anchor: SocketAddr::new(ip1, 40000),
                        samples: 1,
                    },
                    EgressNatProfile {
                        ip: ip2,
                        kind: NatKind::Unknown,
                        delta: 0,
                        anchor: SocketAddr::new(ip2, 41000),
                        samples: 1,
                    },
                ],
                v4_secondary_pools: Vec::new(),
            },
            v4_sock: None,
            v4_iface: None,
            v4_local: Some(local),
            v4_srflx: vec![SocketAddr::new(ip1, 40000), SocketAddr::new(ip2, 41000)],
            v4_upnp: None,
            pending_upnp: None,
            v6_sock: None,
            v6_iface: None,
            v6_local: None,
            v6_srflx: None,
            lan_v4: vec![local],
            extra_v4_socks: Vec::new(),
            primary_stun_v4: Some(SocketAddr::new(stun_a, 3478)),
            secondary_stun_v4: None,
            v4_observed_ordered: Vec::new(),
            v4_samples: 2,
            v4_s2_mapped: None,
            v4_egress_stun_ips: egress_stun_ips,
        };

        // Another sample on ip1 from the SAME STUN server A must NOT classify ip1 as Cone,
        // even though globally 2 distinct STUN IPs (A and B) have replied.
        probe.reclassify_with_extra_sample_from(SocketAddr::new(ip1, 40000), Some(stun_a), true);
        let e1 = probe.profile.v4_egress.iter().find(|e| e.ip == ip1).unwrap();
        assert_eq!(e1.kind, NatKind::Unknown);
        assert_eq!(e1.samples, 2);

        // A sample on ip1 from a SECOND distinct STUN server B upgrades ip1 to Cone.
        probe.reclassify_with_extra_sample_from(SocketAddr::new(ip1, 40000), Some(stun_b), true);
        let e1 = probe.profile.v4_egress.iter().find(|e| e.ip == ip1).unwrap();
        assert_eq!(e1.kind, NatKind::Cone);
        assert_eq!(e1.samples, 3);
    }

    #[test]
    fn incremental_new_egress_uses_s2_mapped_and_classify_ranks_top_4() {
        let local: SocketAddr = "192.168.1.10:50000".parse().unwrap();
        let stun_a: SocketAddr = "192.0.2.10:3478".parse().unwrap();
        let stun_b: SocketAddr = "192.0.2.20:3478".parse().unwrap();
        let ip1: IpAddr = "198.51.100.1".parse().unwrap();
        let ip2: IpAddr = "198.51.100.2".parse().unwrap();
        let ip3: IpAddr = "198.51.100.3".parse().unwrap();
        let ip4: IpAddr = "198.51.100.4".parse().unwrap();
        let ip5: IpAddr = "198.51.100.5".parse().unwrap();
        let ip6: IpAddr = "198.51.100.6".parse().unwrap();

        // 6 egress IPs discovered in order ip1..ip6:
        // - ip5 matches s2_mapped (1 sample) -> must rank #1
        // - ip4 has 3 samples -> must rank #2
        // - ip3 has 2 samples -> must rank #3
        // - ip1 and ip2 have 1 sample each -> ip1 wins tie-break by discovery order (#4)
        // - ip2 and ip6 are truncated.
        let pairs = vec![
            (stun_a, SocketAddr::new(ip1, 40001)),
            (stun_a, SocketAddr::new(ip2, 40002)),
            (stun_a, SocketAddr::new(ip3, 40003)),
            (stun_b, SocketAddr::new(ip3, 40003)),
            (stun_a, SocketAddr::new(ip4, 40004)),
            (stun_b, SocketAddr::new(ip4, 40004)),
            (stun_b, SocketAddr::new(ip4, 40004)),
            (stun_a, SocketAddr::new(ip5, 40005)),
            (stun_a, SocketAddr::new(ip6, 40006)),
        ];
        let ranked = classify_v4_egress_profiles(local, &pairs, Some(SocketAddr::new(ip5, 40005)));
        let ranked_ips: Vec<IpAddr> = ranked.iter().map(|e| e.ip).collect();
        assert_eq!(ranked_ips, vec![ip5, ip4, ip3, ip1]);

        // Incremental new egress IP whose ip matches local/s2_mapped participates in classification.
        let mut probe = ProbeResult {
            profile: NatProfile {
                v4_kind: NatKind::MultiWan,
                v4_delta: 0,
                v4_port_hint: PortPoolHint::Full,
                v6_reachable: false,
                upnp_mapped: false,
                v4_anchor: Some(SocketAddr::new(ip1, 40001)),
                v4_egress: vec![EgressNatProfile {
                    ip: ip1,
                    kind: NatKind::Unknown,
                    delta: 0,
                    anchor: SocketAddr::new(ip1, 40001),
                    samples: 1,
                }],
                v4_secondary_pools: Vec::new(),
            },
            v4_sock: None,
            v4_iface: None,
            v4_local: Some(local),
            v4_srflx: vec![
                SocketAddr::new(ip1, 40001),
                SocketAddr::new(ip2, 42000),
            ],
            v4_upnp: None,
            pending_upnp: None,
            v6_sock: None,
            v6_iface: None,
            v6_local: None,
            v6_srflx: None,
            lan_v4: vec![local],
            extra_v4_socks: Vec::new(),
            primary_stun_v4: Some(stun_a),
            secondary_stun_v4: None,
            v4_observed_ordered: Vec::new(),
            v4_samples: 2,
            v4_s2_mapped: Some(SocketAddr::new(ip2, 42004)),
            v4_egress_stun_ips: HashMap::from([(ip2, HashSet::from([stun_a.ip()]))]),
        };
        probe.reclassify_with_extra_sample_from(
            SocketAddr::new(ip2, 42002),
            Some(stun_b.ip()),
            true,
        );
        let e2 = probe.profile.v4_egress.iter().find(|e| e.ip == ip2).unwrap();
        assert_eq!(e2.kind, NatKind::SymEasyInc);
        assert_eq!(e2.delta, 2);
        // s2_mapped (42004) > 42002, so anchor must incorporate s2_mapped!
        assert_eq!(e2.anchor, SocketAddr::new(ip2, 42004));
    }

    #[test]
    fn classify_dual_pool_sequential_nat_with_outlier_ignores_outlier_in_anchor() {
        let local: SocketAddr = "172.16.5.4:65265".parse().unwrap();
        let pub_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10));

        // Case 1: Incrementing pool with a single high outlier (40997)
        let obs1 = vec![
            SocketAddr::new(pub_ip, 18388),
            SocketAddr::new(pub_ip, 18394),
            SocketAddr::new(pub_ip, 40997),
        ];
        let s2_1 = Some(SocketAddr::new(pub_ip, 18395));
        let (kind1, delta1, _) = classify_v4_nat(local, &obs1, s2_1, None);
        assert_eq!(kind1, NatKind::SymEasyInc);
        assert_eq!(delta1, 1);
        let anchor1 = compute_v4_anchor(kind1, delta1, &obs1, s2_1, None).unwrap();
        assert_eq!(anchor1.port(), 18395);

        // Case 2: Outlier is the very first sample, followed by incrementing cluster
        let obs2 = vec![
            SocketAddr::new(pub_ip, 40215),
            SocketAddr::new(pub_ip, 19174),
            SocketAddr::new(pub_ip, 19178),
        ];
        let s2_2 = Some(SocketAddr::new(pub_ip, 19179));
        let (kind2, delta2, _) = classify_v4_nat(local, &obs2, s2_2, None);
        assert_eq!(kind2, NatKind::SymEasyInc);
        assert_eq!(delta2, 1);
        let anchor2 = compute_v4_anchor(kind2, delta2, &obs2, s2_2, None).unwrap();
        assert_eq!(anchor2.port(), 19179);

        // Case 3: Interleaved dual-pool (Pool A decrementing 22512->22511, Pool B incrementing 36880->36884)
        let obs3 = vec![
            SocketAddr::new(pub_ip, 22512),
            SocketAddr::new(pub_ip, 36880),
            SocketAddr::new(pub_ip, 22511),
        ];
        let s2_3 = Some(SocketAddr::new(pub_ip, 36884));
        let (kind3, delta3, _) = classify_v4_nat(local, &obs3, s2_3, None);
        assert_eq!(kind3, NatKind::SymEasyInc);
        assert_eq!(delta3, 4);
        let anchor3 = compute_v4_anchor(kind3, delta3, &obs3, s2_3, None).unwrap();
        assert_eq!(anchor3.port(), 36884);

        // Case 4: Truly random SymHard remains SymHard
        let obs4 = vec![
            SocketAddr::new(pub_ip, 12000),
            SocketAddr::new(pub_ip, 45000),
            SocketAddr::new(pub_ip, 28000),
        ];
        let s2_4 = Some(SocketAddr::new(pub_ip, 59000));
        let (kind4, delta4, _) = classify_v4_nat(local, &obs4, s2_4, None);
        assert_eq!(kind4, NatKind::SymHard);
        assert_eq!(delta4, 0);
    }

    #[test]
    fn six_sample_dual_pool_clustering_and_primary_pool_port_hint() {
        let local: SocketAddr = "172.16.5.4:51000".parse().unwrap();
        let pub_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 20));

        // 5 observed + s2 = 6 samples split 3+3 across High49k primary pool and low secondary pool.
        // Primary cluster is 50100..50106 (Iana49k); secondary cluster is 18200..18198 (Full).
        let obs = vec![
            SocketAddr::new(pub_ip, 18200),
            SocketAddr::new(pub_ip, 50100),
            SocketAddr::new(pub_ip, 18199),
            SocketAddr::new(pub_ip, 50102),
            SocketAddr::new(pub_ip, 18198),
        ];
        let s2 = Some(SocketAddr::new(pub_ip, 50104));
        let (kind, delta, hint) = classify_v4_nat(local, &obs, s2, None);
        assert_eq!(kind, NatKind::SymEasyInc);
        assert_eq!(delta, 2);
        // PortPoolHint must reflect primary cluster (50100..50104 => Iana49k), NOT dragged to Full by 18200!
        assert_eq!(hint, PortPoolHint::Iana49k);
        let anchor = compute_v4_anchor(kind, delta, &obs, s2, None).unwrap();
        assert_eq!(anchor.port(), 50104);

        let secs = compute_secondary_pools(&obs, s2, Some(anchor));
        assert_eq!(secs.len(), 1);
        assert_eq!(secs[0].anchor.port(), 18198);
        assert_eq!(secs[0].delta, -1);

        // 4-sample 2+2 tie with large random steps (> 16) must NOT false-positive as SymEasy.
        let sym_hard_tie = vec![
            SocketAddr::new(pub_ip, 12000),
            SocketAddr::new(pub_ip, 44000),
            SocketAddr::new(pub_ip, 12050),
        ];
        let s2_tie = Some(SocketAddr::new(pub_ip, 44045));
        let (tie_kind, _, _) = classify_v4_nat(local, &sym_hard_tie, s2_tie, None);
        assert_eq!(tie_kind, NatKind::SymHard);
    }

    #[test]
    fn signed_port_diff_and_anchor_handle_ephemeral_wrap_around() {
        let local: SocketAddr = "192.168.1.10:50000".parse().unwrap();
        let pub_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 30));

        assert_eq!(signed_port_diff(65534, 49153), 3);
        assert_eq!(signed_port_diff(65535, 32768), 1);
        assert_eq!(signed_port_diff(65535, 1024), 1);
        assert_eq!(signed_port_diff(49152, 65535), -1);
        assert_eq!(signed_port_diff(32769, 65534), -3);

        // Incrementing NAT wrapping 65533 -> 65535 -> 49153 -> 49155
        let obs_inc = vec![
            SocketAddr::new(pub_ip, 65533),
            SocketAddr::new(pub_ip, 65535),
            SocketAddr::new(pub_ip, 49153),
        ];
        let s2_inc = Some(SocketAddr::new(pub_ip, 49155));
        let (kind_inc, delta_inc, hint_inc) = classify_v4_nat(local, &obs_inc, s2_inc, None);
        assert_eq!(kind_inc, NatKind::SymEasyInc);
        assert_eq!(delta_inc, 2);
        assert_eq!(hint_inc, PortPoolHint::Iana49k);
        let anchor_inc = compute_v4_anchor(kind_inc, delta_inc, &obs_inc, s2_inc, None).unwrap();
        assert_eq!(anchor_inc.port(), 49155);

        // Decrementing NAT wrapping 32770 -> 32768 -> 65534 -> 65532
        let obs_dec = vec![
            SocketAddr::new(pub_ip, 32770),
            SocketAddr::new(pub_ip, 32768),
            SocketAddr::new(pub_ip, 65534),
        ];
        let s2_dec = Some(SocketAddr::new(pub_ip, 65532));
        let (kind_dec, delta_dec, hint_dec) = classify_v4_nat(local, &obs_dec, s2_dec, None);
        assert_eq!(kind_dec, NatKind::SymEasyDec);
        assert_eq!(delta_dec, -2);
        assert_eq!(hint_dec, PortPoolHint::High32k);
        let anchor_dec = compute_v4_anchor(kind_dec, delta_dec, &obs_dec, s2_dec, None).unwrap();
        assert_eq!(anchor_dec.port(), 65532);
    }

    #[test]
    fn two_sample_port_preserve_requires_p3_or_s2_verification() {
        let local: SocketAddr = "192.168.1.10:50000".parse().unwrap();
        let pub_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 40));
        let obs = vec![
            SocketAddr::new(pub_ip, 50000),
            SocketAddr::new(pub_ip, 23456),
        ];

        // Without p3 or s2_mapped, 2 samples must NOT false-positive as SymPortPreserve.
        let (kind_no_s2, _, _) = classify_v4_nat(local, &obs, None, None);
        assert_eq!(kind_no_s2, NatKind::SymHard);

        // With proximate s2_mapped, SymPortPreserve is verified.
        let (kind_with_s2, delta_with_s2, _) =
            classify_v4_nat(local, &obs, Some(SocketAddr::new(pub_ip, 23458)), None);
        assert_eq!(kind_with_s2, NatKind::SymPortPreserve);
        assert_eq!(delta_with_s2, 2);
    }

    #[test]
    fn incremental_first_transition_to_multiwan_backfills_primary_egress_ip1() {
        let local: SocketAddr = "192.168.1.10:50000".parse().unwrap();
        let ip1: IpAddr = "198.51.100.1".parse().unwrap();
        let ip2: IpAddr = "203.0.113.2".parse().unwrap();
        let stun_a: IpAddr = "192.0.2.10".parse().unwrap();
        let stun_b: IpAddr = "192.0.2.20".parse().unwrap();

        let mut probe = ProbeResult {
            profile: NatProfile {
                v4_kind: NatKind::Unknown,
                v4_delta: 0,
                v4_port_hint: PortPoolHint::Full,
                v6_reachable: false,
                upnp_mapped: false,
                v4_anchor: Some(SocketAddr::new(ip1, 40001)),
                v4_egress: Vec::new(),
                v4_secondary_pools: Vec::new(),
            },
            v4_sock: None,
            v4_iface: None,
            v4_local: Some(local),
            v4_srflx: vec![SocketAddr::new(ip1, 40001)],
            v4_upnp: None,
            pending_upnp: None,
            v6_sock: None,
            v6_iface: None,
            v6_local: None,
            v6_srflx: None,
            lan_v4: vec![local],
            extra_v4_socks: Vec::new(),
            primary_stun_v4: Some(SocketAddr::new(stun_a, 3478)),
            secondary_stun_v4: None,
            v4_observed_ordered: Vec::new(),
            v4_samples: 1,
            v4_s2_mapped: None,
            v4_egress_stun_ips: HashMap::from([(ip1, HashSet::from([stun_a]))]),
        };

        probe.reclassify_with_extra_sample_from(
            SocketAddr::new(ip2, 41002),
            Some(stun_b),
            true,
        );
        assert_eq!(probe.profile.v4_kind, NatKind::MultiWan);
        assert_eq!(probe.profile.v4_egress.len(), 2);
        let e1 = probe.profile.v4_egress.iter().find(|e| e.ip == ip1).expect("IP_1 must be backfilled");
        let e2 = probe.profile.v4_egress.iter().find(|e| e.ip == ip2).expect("IP_2 must be present");
        assert_eq!(e1.samples, 1);
        assert_eq!(e1.anchor, SocketAddr::new(ip1, 40001));
        assert_eq!(e2.samples, 1);
        assert_eq!(e2.anchor, SocketAddr::new(ip2, 41002));
    }

    #[tokio::test]
    async fn probe_stun_batch_ordered_sorts_by_actual_send_sequence_on_retry() {
        use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};

        struct RetryOrderSock {
            target0: SocketAddr,
            target0_attempts: AtomicUsize,
            next_port: AtomicU16,
            pending: tokio::sync::Mutex<Vec<(Vec<u8>, SocketAddr)>>,
        }

        #[async_trait::async_trait]
        impl UdpSocketLike for RetryOrderSock {
            async fn send_to(&self, buf: &[u8], target: SocketAddr) -> std::io::Result<usize> {
                if buf.len() < 20 {
                    return Ok(buf.len());
                }
                // Drop target0 on attempt 0 so target1 allocates port 40000 first,
                // then target0 succeeds on attempt 1 retry with port 40001.
                if target == self.target0 && self.target0_attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Ok(buf.len());
                }
                let port = self.next_port.fetch_add(1, Ordering::SeqCst);
                let mut resp = [0u8; 32];
                resp[0..2].copy_from_slice(&0x0101u16.to_be_bytes());
                resp[2..4].copy_from_slice(&12u16.to_be_bytes());
                resp[4..8].copy_from_slice(&crate::stun::STUN_MAGIC_COOKIE);
                resp[8..20].copy_from_slice(&buf[8..20]);
                resp[20..22].copy_from_slice(&0x0020u16.to_be_bytes());
                resp[22..24].copy_from_slice(&8u16.to_be_bytes());
                resp[25] = 0x01;
                let xport = port ^ 0x2112;
                resp[26..28].copy_from_slice(&xport.to_be_bytes());
                let ip = Ipv4Addr::new(198, 51, 100, 99).octets();
                for i in 0..4 {
                    resp[28 + i] = ip[i] ^ crate::stun::STUN_MAGIC_COOKIE[i];
                }
                self.pending.lock().await.push((resp.to_vec(), target));
                Ok(buf.len())
            }

            async fn recv_from(&self, buf: &mut [u8]) -> std::io::Result<(usize, SocketAddr)> {
                loop {
                    if let Some((pkt, src)) = self.pending.lock().await.pop() {
                        let n = pkt.len().min(buf.len());
                        buf[..n].copy_from_slice(&pkt[..n]);
                        return Ok((n, src));
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }

            fn local_addr(&self) -> std::io::Result<SocketAddr> {
                Ok("192.168.1.5:40000".parse().unwrap())
            }

            fn set_ttl_v4(&self, _ttl: u32) -> std::io::Result<()> {
                Ok(())
            }
        }

        let t0: SocketAddr = "198.51.100.1:3478".parse().unwrap();
        let t1: SocketAddr = "203.0.113.2:3478".parse().unwrap();
        let sock = RetryOrderSock {
            target0: t0,
            target0_attempts: AtomicUsize::new(0),
            next_port: AtomicU16::new(40000),
            pending: tokio::sync::Mutex::new(Vec::new()),
        };
        let entries = probe_stun_batch_ordered(&sock, &[t0, t1], &[30, 60]).await;
        assert_eq!(entries.len(), 2);
        // target1 succeeded on attempt 0 (port 40000), target0 on attempt 1 (port 40001).
        // Ordered output must place 40000 BEFORE 40001 (no false inversion).
        assert_eq!(entries[0].mapped.port(), 40000);
        assert_eq!(entries[1].mapped.port(), 40001);
        assert!(entries[0].send_seq < entries[1].send_seq);
    }

    #[tokio::test]
    async fn ipv6_stun_falls_back_to_second_target_when_first_times_out() {
        use crate::stun::STUN_MAGIC_COOKIE;
        use crate::transport::{OsSocketFactory, UdpSocketFactory};
        use std::net::Ipv6Addr;

        let Ok(dead_srv) = tokio::net::UdpSocket::bind("[::1]:0").await else {
            return;
        };
        let dead_addr = dead_srv.local_addr().unwrap();
        let live_srv = tokio::net::UdpSocket::bind("[::1]:0").await.unwrap();
        let live_addr = live_srv.local_addr().unwrap();

        let srv_task = tokio::spawn(async move {
            let mut buf = [0u8; 256];
            if let Ok((n, peer)) = live_srv.recv_from(&mut buf).await {
                if n >= 20 && buf[0..2] == [0x00, 0x01] && buf[4..8] == STUN_MAGIC_COOKIE {
                    let mut txid = [0u8; 12];
                    txid.copy_from_slice(&buf[8..20]);
                    let SocketAddr::V6(peer6) = peer else { return };
                    let mut resp = Vec::with_capacity(44);
                    resp.extend_from_slice(&0x0101u16.to_be_bytes());
                    resp.extend_from_slice(&24u16.to_be_bytes());
                    resp.extend_from_slice(&STUN_MAGIC_COOKIE);
                    resp.extend_from_slice(&txid);
                    resp.extend_from_slice(&0x0020u16.to_be_bytes());
                    resp.extend_from_slice(&20u16.to_be_bytes());
                    resp.push(0);
                    resp.push(0x02);
                    let xport = peer6.port() ^ 0x2112;
                    resp.extend_from_slice(&xport.to_be_bytes());
                    let mut mask = [0u8; 16];
                    mask[0..4].copy_from_slice(&STUN_MAGIC_COOKIE);
                    mask[4..16].copy_from_slice(&txid);
                    let octs = Ipv6Addr::new(0x2409, 0x8a00, 0x1234, 1, 0, 0, 0, 0x88).octets();
                    for i in 0..16 {
                        resp.push(octs[i] ^ mask[i]);
                    }
                    let _ = live_srv.send_to(&resp, peer).await;
                }
            }
        });

        let client_sock = OsSocketFactory::new(None).bind_v6(Ipv6Addr::LOCALHOST, 0, 0).unwrap();
        let targets = [dead_addr, live_addr];
        let mut mapped = None;
        for (i, &stun6) in targets.iter().enumerate() {
            let delays: &[u64] = if i == 0 { &[80, 120] } else { &[80, 120] };
            if let Some(hit) = probe_binding(client_sock.as_ref(), stun6, delays).await {
                mapped = Some(hit);
                break;
            }
        }
        let _ = srv_task.await;
        drop(dead_srv);
        assert!(mapped.is_some(), "backup IPv6 STUN server must recover after primary timeout");
    }

    #[test]
    fn extract_sequential_clusters_separates_nearby_opposite_sign_pools() {
        let ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 30));
        // Pool A decrementing (-2): 40050 -> 40048 -> 40046
        // Pool B incrementing (+3): 40100 -> 40103 -> 40106 (only 50 ports away, <= 128!)
        let samples = vec![
            SocketAddr::new(ip, 40050),
            SocketAddr::new(ip, 40100),
            SocketAddr::new(ip, 40048),
            SocketAddr::new(ip, 40103),
            SocketAddr::new(ip, 40046),
            SocketAddr::new(ip, 40106),
        ];
        let clusters = extract_sequential_clusters(&samples);
        assert_eq!(clusters.len(), 2, "opposite-sign nearby pools must stay separate");
        let deltas: Vec<i16> = clusters.iter().map(|c| c.delta).collect();
        assert!(deltas.contains(&-2));
        assert!(deltas.contains(&3));
    }

    #[test]
    fn reclassify_uses_ordered_observations_not_reordered_srflx() {
        let ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 31));
        let ordered = vec![
            SocketAddr::new(ip, 41000),
            SocketAddr::new(ip, 41002),
            SocketAddr::new(ip, 41004),
        ];
        // Deliberately reordered v4_srflx (anchor 41004 first!) like production probe_nat_profile does
        let reordered = vec![
            SocketAddr::new(ip, 41004),
            SocketAddr::new(ip, 41000),
            SocketAddr::new(ip, 41002),
        ];
        let mut probe = ProbeResult {
            profile: NatProfile {
                v4_kind: NatKind::SymEasyInc,
                v4_delta: 2,
                v4_port_hint: PortPoolHint::High32k,
                v6_reachable: false,
                upnp_mapped: false,
                v4_anchor: Some(SocketAddr::new(ip, 41004)),
                v4_egress: Vec::new(),
                v4_secondary_pools: Vec::new(),
            },
            v4_sock: None,
            v4_iface: None,
            v4_local: Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)), 50000)),
            v4_srflx: reordered,
            v4_upnp: None,
            pending_upnp: None,
            v6_sock: None,
            v6_iface: None,
            v6_local: None,
            v6_srflx: None,
            lan_v4: Vec::new(),
            extra_v4_socks: Vec::new(),
            primary_stun_v4: None,
            secondary_stun_v4: None,
            v4_observed_ordered: ordered,
            v4_samples: 3,
            v4_s2_mapped: None,
            v4_egress_stun_ips: HashMap::new(),
        };
        probe.reclassify_with_extra_sample(SocketAddr::new(ip, 41006), true);
        assert_eq!(probe.profile.v4_kind, NatKind::SymEasyInc);
        assert_eq!(probe.profile.v4_delta, 2);
        assert_eq!(probe.profile.v4_anchor, Some(SocketAddr::new(ip, 41006)));
    }
}
