use crate::{
    net_iface::{
        enumerate_physical_interfaces, resolve_ipv4_via_direct_dns_outcome,
        resolve_ipv6_via_direct_dns_outcome, usable, DirectDnsOutcome,
    },
    transport::UdpSocketLike,
};
use rand::RngCore;
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};

pub const STUN_PRIMARY_PORT: u16 = 3478;
pub const STUN_ALT_PORT: u16 = 3479;
pub const STUN_MAGIC_COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];
pub const DEFAULT_STUN_DELAYS_MS: &[u64] = &[120, 220, 320];

const OS_DNS_LOOKUP_TIMEOUT: Duration = Duration::from_millis(400);

const DOMESTIC_STUN_FALLBACKS: &[(&str, u16)] = &[
    ("stun.hitv.com", 3478),
    ("stun.chat.bilibili.com", 3478),
    ("stun.cloudflare.com", 3478),
    ("stun.l.google.com", 19302),
    ("stun.miwifi.com", 3478),
];

/// Verified dual-stack STUN servers with AAAA records, ordered domestic-first.
const IPV6_STUN_FALLBACKS: &[(&str, u16)] = &[
    ("stun.hitv.com", 3478),
    ("stun.cloudflare.com", 3478),
    ("stun.l.google.com", 19302),
];
const DOMESTIC_IPV6_FALLBACK_COUNT: usize = 1;

pub fn build_binding_request(txid: [u8; 12]) -> [u8; 20] {
    let mut req = [0u8; 20];
    req[0..2].copy_from_slice(&0x0001u16.to_be_bytes());
    req[2..4].copy_from_slice(&0u16.to_be_bytes());
    req[4..8].copy_from_slice(&STUN_MAGIC_COOKIE);
    req[8..20].copy_from_slice(&txid);
    req
}

pub fn parse_binding_response(packet: &[u8], txid: &[u8; 12]) -> Option<SocketAddr> {
    if packet.len() < 20
        || packet[0..2] != [0x01, 0x01]
        || packet[4..8] != STUN_MAGIC_COOKIE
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
        if matches!(attr_type, 0x0020 | 0x8020) && val.len() >= 8 {
            if val[1] == 0x01 {
                let port = u16::from_be_bytes([val[2], val[3]]) ^ 0x2112;
                let ip = Ipv4Addr::new(
                    val[4] ^ STUN_MAGIC_COOKIE[0],
                    val[5] ^ STUN_MAGIC_COOKIE[1],
                    val[6] ^ STUN_MAGIC_COOKIE[2],
                    val[7] ^ STUN_MAGIC_COOKIE[3],
                );
                return Some(SocketAddr::new(IpAddr::V4(ip), port));
            } else if val[1] == 0x02 && val.len() >= 20 {
                let port = u16::from_be_bytes([val[2], val[3]]) ^ 0x2112;
                let mut octets = [0u8; 16];
                for i in 0..4 {
                    octets[i] = val[4 + i] ^ STUN_MAGIC_COOKIE[i];
                }
                for i in 0..12 {
                    octets[4 + i] = val[8 + i] ^ txid[i];
                }
                return Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port));
            }
        }
        if attr_type == 0x0001 && mapped_fallback.is_none() && val.len() >= 8 {
            if val[1] == 0x01 {
                let port = u16::from_be_bytes([val[2], val[3]]);
                let ip = Ipv4Addr::new(val[4], val[5], val[6], val[7]);
                mapped_fallback = Some(SocketAddr::new(IpAddr::V4(ip), port));
            } else if val[1] == 0x02 && val.len() >= 20 {
                let port = u16::from_be_bytes([val[2], val[3]]);
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&val[4..20]);
                mapped_fallback = Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port));
            }
        }
        pos = val_start + ((attr_len + 3) & !3);
    }
    mapped_fallback
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StunBatchEntry {
    pub target_idx: usize,
    pub target: SocketAddr,
    pub mapped: SocketAddr,
    pub send_seq: u64,
}

pub async fn probe_binding(
    sock: &dyn UdpSocketLike,
    server: SocketAddr,
    delays_ms: &[u64],
) -> Option<SocketAddr> {
    probe_stun_batch(sock, &[server], delays_ms)
        .await
        .into_iter()
        .next()
        .flatten()
}

pub async fn probe_stun_batch(
    sock: &dyn UdpSocketLike,
    targets: &[SocketAddr],
    delays_ms: &[u64],
) -> Vec<Option<SocketAddr>> {
    let entries = probe_stun_batch_ordered(sock, targets, delays_ms).await;
    let mut results = vec![None; targets.len()];
    for entry in entries {
        if entry.target_idx < results.len() {
            results[entry.target_idx] = Some(entry.mapped);
        }
    }
    results
}

/// Probes all `targets` in parallel with micro-staggering and returns successful
/// STUN responses sorted by the actual outbound send sequence (`send_seq`) that
/// produced each response, preventing packet-loss retransmissions from creating
/// false port-order inversions in downstream symmetric-NAT clustering.
pub async fn probe_stun_batch_ordered(
    sock: &dyn UdpSocketLike,
    targets: &[SocketAddr],
    delays_ms: &[u64],
) -> Vec<StunBatchEntry> {
    if targets.is_empty() {
        return Vec::new();
    }
    let mut results: Vec<Option<(SocketAddr, u64)>> = vec![None; targets.len()];
    // Track every transmitted (txid, target_idx, send_seq) across retries so each reply
    // maps back to the exact outbound send that allocated its NAT binding.
    let mut sent_txids: Vec<([u8; 12], usize, u64)> = Vec::with_capacity(targets.len() * delays_ms.len());
    let mut next_send_seq: u64 = 0;
    let mut buf = [0u8; 512];

    let has_diff_ip_target = targets.len() >= 2
        && targets[1..].iter().any(|t| t.ip() != targets[0].ip());
    let batch_started = tokio::time::Instant::now();

    for (attempt_idx, &wait_ms) in delays_ms.iter().enumerate() {
        let mut sent_any = false;
        for (idx, &target) in targets.iter().enumerate() {
            if results[idx].is_some() {
                continue;
            }
            // Micro-stagger initial probes on multi-target batches so sequential symmetric NATs
            // allocate ports in deterministic target order (targets[0] -> [1] -> [2]).
            if attempt_idx == 0 && sent_any && targets.len() > 1 {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            let mut txid = [0u8; 12];
            rand::thread_rng().fill_bytes(&mut txid);
            let req = build_binding_request(txid);
            if sock.send_to(&req, target).await.is_ok() {
                let seq = next_send_seq;
                next_send_seq += 1;
                sent_txids.push((txid, idx, seq));
                sent_any = true;
            }
        }
        if !sent_any {
            break;
        }
        let has_diff_ip_reply = |res: &[Option<(SocketAddr, u64)>]| -> bool {
            let mut first_ip: Option<IpAddr> = None;
            for (i, r) in res.iter().enumerate() {
                if r.is_some() {
                    let ip = targets[i].ip();
                    match first_ip {
                        None => first_ip = Some(ip),
                        Some(prev) if prev != ip => return true,
                        _ => {}
                    }
                }
            }
            false
        };
        let has_primary_and_diff_ip = |res: &[Option<(SocketAddr, u64)>]| -> bool {
            res[0].is_some()
                && res
                    .iter()
                    .enumerate()
                    .skip(1)
                    .any(|(i, r)| r.is_some() && targets[i].ip() != targets[0].ip())
        };
        let has_same_ip_pair = |res: &[Option<(SocketAddr, u64)>]| -> bool {
            targets.len() >= 2 && res[0].is_some() && res[1..].iter().any(Option::is_some)
        };
        let has_distinct_mapped_ports = |res: &[Option<(SocketAddr, u64)>]| -> bool {
            let mut first_port: Option<u16> = None;
            for (mapped, _) in res.iter().flatten() {
                match first_port {
                    None => first_port = Some(mapped.port()),
                    Some(p) if p != mapped.port() => return true,
                    _ => {}
                }
            }
            false
        };
        let replied_count = |res: &[Option<(SocketAddr, u64)>]| -> usize {
            res.iter().filter(|r| r.is_some()).count()
        };
        let need_more_sym_samples = |res: &[Option<(SocketAddr, u64)>]| -> bool {
            targets.len() >= 4
                && has_distinct_mapped_ports(res)
                && replied_count(res) < targets.len().min(6)
        };
        let effective_wait_ms = wait_ms;
        let base_deadline = tokio::time::Instant::now() + Duration::from_millis(effective_wait_ms);
        let mut grace_deadline: Option<tokio::time::Instant> = None;

        loop {
            if results.iter().all(Option::is_some) {
                break;
            }
            if !has_diff_ip_target && has_same_ip_pair(&results) {
                break;
            }
            if has_diff_ip_target {
                if has_primary_and_diff_ip(&results) {
                    if need_more_sym_samples(&results) {
                        // Symmetric NAT detected (different mapped ports) with >= 4 STUN targets:
                        // keep a 120ms window so we collect 4+ samples and avoid 2+1 delta=0 or 2+2 ties.
                        let g = batch_started + Duration::from_millis(120);
                        let g = g.max(tokio::time::Instant::now() + Duration::from_millis(25));
                        grace_deadline = Some(grace_deadline.map_or(g, |prev| prev.max(g)));
                    } else {
                        // Cone NAT or >= 4 symmetric replies collected: brief 25ms window for stragglers.
                        let g = tokio::time::Instant::now() + Duration::from_millis(25);
                        grace_deadline = Some(grace_deadline.map_or(g, |prev| prev.min(g)));
                    }
                } else if has_diff_ip_reply(&results) {
                    // Two non-primary STUNs replied fast, but primary target[0] hasn't replied yet.
                    // Keep waiting up to 120ms from batch start so higher-RTT primary :3478/:3479
                    // replies are not truncated.
                    let min_wait_until = batch_started + Duration::from_millis(120);
                    let g = min_wait_until.max(tokio::time::Instant::now() + Duration::from_millis(25));
                    grace_deadline.get_or_insert(g);
                } else if has_same_ip_pair(&results) && attempt_idx == 0 {
                    // Primary + same-IP alt port replied on attempt 0; keep at least 150ms open for a
                    // different-IP secondary STUN before retransmitting, so slower/cross-ISP STUN
                    // servers can still classify Cone vs Address-Dependent Mapping NAT.
                    grace_deadline.get_or_insert_with(|| {
                        tokio::time::Instant::now() + Duration::from_millis(150)
                    });
                }
            }
            let active_deadline = grace_deadline.map_or(base_deadline, |g| g.min(base_deadline));
            let remaining = active_deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, sock.recv_from(&mut buf)).await {
                Ok(Ok((n, src))) => {
                    for &(ref txid, idx, seq) in &sent_txids {
                        if results[idx].is_none()
                            && src.port() == targets[idx].port()
                            && src.ip().to_canonical() == targets[idx].ip().to_canonical()
                        {
                            if let Some(mapped) = parse_binding_response(&buf[..n], txid) {
                                if mapped.is_ipv6() == targets[idx].is_ipv6()
                                    && mapped.port() != 0
                                    && usable(mapped.ip())
                                {
                                    results[idx] = Some((mapped, seq));
                                    break;
                                }
                            }
                        }
                    }
                }
                Ok(Err(e)) if crate::net_iface::is_transient_udp_recv_error(&e) => continue,
                Ok(Err(_)) | Err(_) => break,
            }
        }
        if results.iter().all(Option::is_some)
            || (has_primary_and_diff_ip(&results)
                && (!need_more_sym_samples(&results)
                    || batch_started.elapsed() >= Duration::from_millis(120)))
            || (has_diff_ip_reply(&results) && batch_started.elapsed() >= Duration::from_millis(120))
            || (!has_diff_ip_target && has_same_ip_pair(&results))
            || (!has_diff_ip_target && attempt_idx >= 1 && results.iter().any(Option::is_some))
        {
            break;
        }
    }
    let mut entries: Vec<StunBatchEntry> = results
        .into_iter()
        .enumerate()
        .filter_map(|(target_idx, opt)| {
            let (mapped, send_seq) = opt?;
            Some(StunBatchEntry {
                target_idx,
                target: targets[target_idx],
                mapped,
                send_seq,
            })
        })
        .collect();
    entries.sort_by_key(|e| (e.send_seq, e.target_idx));
    entries
}

fn strip_ipv6_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host)
}

fn bind_unbound_dns_v4_socket() -> Option<tokio::net::UdpSocket> {
    let std_sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    crate::net_iface::disable_udp_connreset(&std_sock);
    std_sock.set_nonblocking(true).ok()?;
    tokio::net::UdpSocket::from_std(std_sock).ok()
}

fn bind_direct_dns_v4_socket() -> Option<(tokio::net::UdpSocket, bool)> {
    let phys = enumerate_physical_interfaces();
    if let Some(iface) = phys.ipv4.first() {
        if let Ok(std_sock) = std::net::UdpSocket::bind(SocketAddr::from((iface.ip, 0))) {
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            {
                use std::os::fd::AsRawFd;
                crate::net_iface::set_apple_bound_if_v4(std_sock.as_raw_fd(), iface.if_index);
            }
            #[cfg(target_os = "linux")]
            {
                use std::os::fd::AsRawFd;
                crate::net_iface::set_linux_bound_if(std_sock.as_raw_fd(), iface.if_index);
            }
            #[cfg(windows)]
            {
                crate::net_iface::set_windows_unicast_if_v4(&std_sock, iface.if_index);
                crate::net_iface::disable_udp_connreset(&std_sock);
            }
            if std_sock.set_nonblocking(true).is_ok() {
                if let Ok(tokio_sock) = tokio::net::UdpSocket::from_std(std_sock) {
                    return Some((tokio_sock, true));
                }
            }
        }
    }
    bind_unbound_dns_v4_socket().map(|sock| (sock, false))
}

pub async fn resolve_ipv4_addr(host: &str, port: u16) -> Option<SocketAddr> {
    let bare = strip_ipv6_brackets(host);
    if bare.parse::<Ipv6Addr>().is_ok() {
        return None;
    }
    if let Ok(ip) = bare.parse::<Ipv4Addr>() {
        return usable(IpAddr::V4(ip)).then_some(SocketAddr::new(IpAddr::V4(ip), port));
    }
    if let Ok(Ok(mut list)) =
        tokio::time::timeout(OS_DNS_LOOKUP_TIMEOUT, tokio::net::lookup_host((bare, port))).await
    {
        if let Some(addr) = list.find(|a| a.is_ipv4() && usable(a.ip())) {
            return Some(addr);
        }
    }
    let (sock, bound_physical) = bind_direct_dns_v4_socket()?;
    match resolve_ipv4_via_direct_dns_outcome(&sock, bare, port).await {
        DirectDnsOutcome::Found(addr) => return Some(addr),
        DirectDnsOutcome::NoRecord => return None,
        DirectDnsOutcome::Ignore => {}
    }
    if bound_physical {
        if let Some(unbound) = bind_unbound_dns_v4_socket() {
            if let DirectDnsOutcome::Found(addr) =
                resolve_ipv4_via_direct_dns_outcome(&unbound, bare, port).await
            {
                return Some(addr);
            }
        }
    }
    None
}

pub async fn resolve_ipv6_addr(host: &str, port: u16) -> Option<SocketAddr> {
    let bare = strip_ipv6_brackets(host);
    if bare.parse::<Ipv4Addr>().is_ok() {
        return None;
    }
    if let Ok(ip) = bare.parse::<Ipv6Addr>() {
        return crate::net_iface::is_global_ipv6(ip)
            .then_some(SocketAddr::new(IpAddr::V6(ip), port));
    }
    if let Ok(Ok(mut list)) =
        tokio::time::timeout(OS_DNS_LOOKUP_TIMEOUT, tokio::net::lookup_host((bare, port))).await
    {
        if let Some(addr) =
            list.find(|a| matches!(a.ip(), IpAddr::V6(ip) if crate::net_iface::is_global_ipv6(ip)))
        {
            return Some(addr);
        }
    }
    let (sock, bound_physical) = bind_direct_dns_v4_socket()?;
    match resolve_ipv6_via_direct_dns_outcome(&sock, bare, port).await {
        DirectDnsOutcome::Found(addr) => return Some(addr),
        DirectDnsOutcome::NoRecord => return None,
        DirectDnsOutcome::Ignore => {}
    }
    if bound_physical {
        if let Some(unbound) = bind_unbound_dns_v4_socket() {
            if let DirectDnsOutcome::Found(addr) =
                resolve_ipv6_via_direct_dns_outcome(&unbound, bare, port).await
            {
                return Some(addr);
            }
        }
    }
    None
}

pub(crate) async fn resolve_extra_stun_v4(extra_stun: &[String], primary_ip: IpAddr) -> Option<SocketAddr> {
    for entry in extra_stun.iter().take(8) {
        if let Ok(addr) = entry.parse::<SocketAddr>() {
            if addr.port() != 0 && addr.is_ipv4() && addr.ip() != primary_ip && usable(addr.ip()) {
                return Some(addr);
            }
        } else if let Some((h, p_str)) = entry.rsplit_once(':') {
            if let Some(port) = p_str.parse::<u16>().ok().filter(|port| *port != 0) {
                if let Some(addr) = resolve_ipv4_addr(h, port).await {
                    if addr.ip() != primary_ip {
                        return Some(addr);
                    }
                }
            }
        }
    }
    None
}

pub async fn resolve_secondary_stun_v4_many(
    extra_stun: &[String],
    primary_ip: IpAddr,
    max_count: usize,
) -> Vec<SocketAddr> {
    if max_count == 0 {
        return Vec::new();
    }
    let mut out: Vec<SocketAddr> = Vec::with_capacity(max_count);
    let mut seen_ips: std::collections::HashSet<IpAddr> = std::collections::HashSet::new();
    if !primary_ip.is_unspecified() {
        seen_ips.insert(primary_ip);
    }

    let mut set = tokio::task::JoinSet::new();
    let mut pri = 0usize;
    for entry in extra_stun.iter().take(8) {
        if let Ok(addr) = entry.parse::<SocketAddr>() {
            if addr.port() != 0 && addr.is_ipv4() && usable(addr.ip()) && seen_ips.insert(addr.ip()) {
                out.push(addr);
                if out.len() >= max_count {
                    return out;
                }
            }
        } else if let Some((h, p_str)) = entry.rsplit_once(':') {
            if let Some(port) = p_str.parse::<u16>().ok().filter(|port| *port != 0) {
                let host = h.to_owned();
                let my_pri = pri;
                pri += 1;
                set.spawn(async move { (my_pri, resolve_ipv4_addr(&host, port).await) });
            }
        }
    }
    let domestic_pri_limit = pri + 2; // extra_stun + hitv + bilibili primary domestic STUNs
    for &(host, port) in DOMESTIC_STUN_FALLBACKS {
        let my_pri = pri;
        pri += 1;
        set.spawn(async move { (my_pri, resolve_ipv4_addr(host, port).await) });
    }

    let mut resolved: Vec<(usize, SocketAddr)> = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(800);
    let mut grace_after_enough: Option<tokio::time::Instant> = None;
    loop {
        let domestic_hits = resolved.iter().filter(|(p, _)| *p < domestic_pri_limit).count();
        if out.len() + domestic_hits >= max_count {
            break;
        }
        if out.len() + resolved.len() >= max_count && grace_after_enough.is_none() {
            // Give domestic STUN DNS lookups a brief 120ms window so a fast poisoned foreign
            // DNS reply cannot evict domestic servers.
            grace_after_enough = Some(tokio::time::Instant::now() + Duration::from_millis(120));
        }
        let active_deadline = grace_after_enough.map_or(deadline, |g| g.min(deadline));
        let remaining = active_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, set.join_next()).await {
            Ok(Some(Ok((my_pri, Some(addr)))))
                if addr.is_ipv4() && usable(addr.ip()) && seen_ips.insert(addr.ip()) =>
            {
                resolved.push((my_pri, addr));
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
    }
    set.abort_all();
    resolved.sort_by_key(|(my_pri, _)| *my_pri);
    for (_, addr) in resolved {
        if out.len() >= max_count {
            break;
        }
        out.push(addr);
    }
    out
}

pub async fn resolve_secondary_stun_v4(extra_stun: &[String], primary_ip: IpAddr) -> Option<SocketAddr> {
    resolve_secondary_stun_v4_many(extra_stun, primary_ip, 1)
        .await
        .into_iter()
        .next()
}

/// Concurrently resolves up to `max_count` distinct global IPv6 STUN servers from
/// `primary_host`, `extra_stun`, and `IPV6_STUN_FALLBACKS`, preserving domestic priority
/// (giving domestic candidates a 120ms grace window so fast overseas DNS replies cannot
/// preempt `stun.hitv.com:3478`).
pub async fn resolve_stun_v6_many(
    primary_host: Option<&str>,
    extra_stun: &[String],
    max_count: usize,
) -> Vec<SocketAddr> {
    if max_count == 0 {
        return Vec::new();
    }
    let mut out: Vec<SocketAddr> = Vec::with_capacity(max_count);
    let mut seen_ips: std::collections::HashSet<IpAddr> = std::collections::HashSet::new();
    let mut set = tokio::task::JoinSet::new();
    let mut pri = 0usize;

    if let Some(host) = primary_host {
        let bare = strip_ipv6_brackets(host);
        if bare.parse::<Ipv4Addr>().is_err() {
            if let Ok(ip6) = bare.parse::<Ipv6Addr>() {
                if crate::net_iface::is_global_ipv6(ip6) && seen_ips.insert(IpAddr::V6(ip6)) {
                    out.push(SocketAddr::new(IpAddr::V6(ip6), STUN_PRIMARY_PORT));
                    if out.len() >= max_count {
                        return out;
                    }
                }
            } else {
                let h = bare.to_owned();
                let my_pri = pri;
                pri += 1;
                set.spawn(async move { (my_pri, resolve_ipv6_addr(&h, STUN_PRIMARY_PORT).await) });
            }
        }
    }

    for entry in extra_stun.iter().take(8) {
        if let Ok(addr) = entry.parse::<SocketAddr>() {
            if addr.port() != 0
                && matches!(addr.ip(), IpAddr::V6(ip6) if crate::net_iface::is_global_ipv6(ip6))
                && seen_ips.insert(addr.ip())
            {
                out.push(addr);
                if out.len() >= max_count {
                    return out;
                }
            }
        } else if let Some((h, p_str)) = entry.rsplit_once(':') {
            if let Some(port) = p_str.parse::<u16>().ok().filter(|port| *port != 0) {
                let bare = h.trim_matches(['[', ']']);
                if bare.parse::<Ipv4Addr>().is_err() {
                    let host_owned = bare.to_owned();
                    let my_pri = pri;
                    pri += 1;
                    set.spawn(async move { (my_pri, resolve_ipv6_addr(&host_owned, port).await) });
                }
            }
        }
    }

    let domestic_pri_limit = pri + DOMESTIC_IPV6_FALLBACK_COUNT;
    for &(host, port) in IPV6_STUN_FALLBACKS {
        let my_pri = pri;
        pri += 1;
        set.spawn(async move { (my_pri, resolve_ipv6_addr(host, port).await) });
    }

    let mut resolved: Vec<(usize, SocketAddr)> = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(850);
    let mut grace_after_any: Option<tokio::time::Instant> = None;
    loop {
        let domestic_hits = resolved.iter().filter(|(p, _)| *p < domestic_pri_limit).count();
        if out.len() + domestic_hits >= max_count {
            break;
        }
        if !resolved.is_empty() && domestic_hits == 0 && grace_after_any.is_none() {
            // Overseas DNS answered first; allow 150ms grace for domestic `stun.hitv.com` AAAA.
            grace_after_any = Some(tokio::time::Instant::now() + Duration::from_millis(150));
        } else if out.len() + resolved.len() >= max_count && grace_after_any.is_none() {
            grace_after_any = Some(tokio::time::Instant::now() + Duration::from_millis(120));
        }
        let active_deadline = grace_after_any.map_or(deadline, |g| g.min(deadline));
        let remaining = active_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, set.join_next()).await {
            Ok(Some(Ok((my_pri, Some(addr)))))
                if matches!(addr.ip(), IpAddr::V6(ip6) if crate::net_iface::is_global_ipv6(ip6))
                    && seen_ips.insert(addr.ip()) =>
            {
                resolved.push((my_pri, addr));
            }
            Ok(Some(_)) => {}
            Ok(None) | Err(_) => break,
        }
    }
    set.abort_all();
    resolved.sort_by_key(|(my_pri, _)| *my_pri);
    for (_, addr) in resolved {
        if out.len() >= max_count {
            break;
        }
        out.push(addr);
    }
    out
}

pub async fn resolve_fallback_stun_v6(extra_stun: &[String]) -> Option<SocketAddr> {
    resolve_stun_v6_many(None, extra_stun, 1)
        .await
        .into_iter()
        .next()
}
