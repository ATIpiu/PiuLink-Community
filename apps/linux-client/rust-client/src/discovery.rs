//! Pure-Rust LAN Host Discovery for `piulink-linux-client` & `piulink-linux`.
//!
//! Combines three concurrent zero-external-dependency discovery mechanisms:
//! 1. Multicast DNS (`224.0.0.251:5353`) DNS-SD PTR query for `_nvstream._tcp.local` and `_piulink._tcp.local`;
//! 2. Linux kernel ARP neighbor table (`/proc/net/arp`) with automatic hardware MAC enrichment;
//! 3. Bounded concurrent `/serverinfo` sweep across active physical `/24` LAN IPv4 subnets.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::gamestream::{fetch_server_info, HostServerSummary};
use crate::invite::is_clash_fake_ip;
use crate::{find_host_record, host_primary_action, local_host, ComputerRegistry, DEFAULT_COMPANION_PORT};

const MDNS_MULTICAST_V4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_PORT: u16 = 5353;
const DEFAULT_HTTP_PORT: u16 = 48989;
const SUBNET_SWEEP_WORKERS: usize = 48;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredLanHost {
    pub uuid: String,
    pub name: String,
    pub address: String,
    pub http_port: u16,
    pub https_port: u16,
    pub companion_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    pub paired: bool,
    pub already_saved: bool,
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct DiscoverOptions {
    pub port: u16,
    pub timeout: Duration,
    pub include_self: bool,
}

impl Default for DiscoverOptions {
    fn default() -> Self {
        Self {
            port: DEFAULT_HTTP_PORT,
            timeout: Duration::from_millis(1500),
            include_self: false,
        }
    }
}

/// Normalizes a 6-octet MAC address string (`AA:BB:CC:DD:EE:FF`), filtering out all-zero
/// (`00:00:00:00:00:00`), broadcast (`FF:FF:FF:FF:FF:FF`), and multicast MACs.
pub fn normalize_unicast_mac(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw
        .trim()
        .split([':', '-'])
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() != 6 {
        return None;
    }
    let mut bytes = [0u8; 6];
    for (idx, seg) in parts.iter().enumerate() {
        if seg.len() > 2 {
            return None;
        }
        bytes[idx] = u8::from_str_radix(seg, 16).ok()?;
    }
    if bytes.iter().all(|&b| b == 0) || bytes.iter().all(|&b| b == 0xFF) || (bytes[0] & 1) != 0 {
        return None;
    }
    Some(format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5]
    ))
}

fn is_candidate_lan_ipv4(v4: Ipv4Addr) -> bool {
    if v4.is_loopback()
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_broadcast()
        || v4.is_unspecified()
        || is_clash_fake_ip(IpAddr::V4(v4))
    {
        return false;
    }
    let [a, b, _, d] = v4.octets();
    if d == 0 || d == 255 {
        return false;
    }
    // RFC1918 private LAN ranges (10/8, 172.16/12, 192.168/16)
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168)
}

fn is_virtual_interface_name(ifname: &str) -> bool {
    let lower = ifname.trim().to_ascii_lowercase();
    lower == "lo"
        || lower.starts_with("docker")
        || lower.starts_with("br-")
        || lower.starts_with("veth")
        || lower.starts_with("virbr")
        || lower.starts_with("tun")
        || lower.starts_with("tap")
        || lower.starts_with("tailscale")
        || lower.starts_with("wg")
        || lower.starts_with("zt")
        || lower.starts_with("utun")
        || lower.starts_with("meta")
        || lower.starts_with("clash")
}

/// Parses `/proc/net/arp` content into a map of reachable LAN `Ipv4Addr -> Option<MAC>`.
pub fn parse_proc_net_arp(content: &str) -> BTreeMap<Ipv4Addr, Option<String>> {
    let mut out = BTreeMap::new();
    for line in content.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 6 {
            continue;
        }
        let Ok(ip) = cols[0].parse::<Ipv4Addr>() else {
            continue;
        };
        if !is_candidate_lan_ipv4(ip) {
            continue;
        }
        let flags = cols[2];
        let hw_addr = cols[3];
        let dev = cols[5];
        if is_virtual_interface_name(dev) || flags == "0x0" {
            continue;
        }
        let mac = normalize_unicast_mac(hw_addr);
        out.insert(ip, mac);
    }
    out
}

/// Parses `ip -o -4 addr show` output into `(local_physical_lan_ips, all_self_ips)`.
pub fn parse_ip_o4_addr_show(output: &str) -> (Vec<(Ipv4Addr, u8)>, BTreeSet<Ipv4Addr>) {
    let mut physical = Vec::new();
    let mut all_self = BTreeSet::new();
    for line in output.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 {
            continue;
        }
        let ifname = cols[1];
        let Some(inet_pos) = cols.iter().position(|&t| t == "inet") else {
            continue;
        };
        let Some(cidr) = cols.get(inet_pos + 1) else {
            continue;
        };
        let (ip_str, prefix_str) = cidr.split_once('/').unwrap_or((cidr, "24"));
        let Ok(ip) = ip_str.parse::<Ipv4Addr>() else {
            continue;
        };
        let prefix: u8 = prefix_str.parse().unwrap_or(24);
        all_self.insert(ip);
        if !is_virtual_interface_name(ifname) && is_candidate_lan_ipv4(ip) {
            physical.push((ip, prefix));
        }
    }
    (physical, all_self)
}

fn detect_local_lan_interfaces() -> (Vec<(Ipv4Addr, u8)>, BTreeSet<Ipv4Addr>) {
    if let Ok(out) = Command::new("ip").args(["-o", "-4", "addr", "show"]).output() {
        if out.status.success() {
            let parsed = parse_ip_o4_addr_show(&String::from_utf8_lossy(&out.stdout));
            if !parsed.0.is_empty() || !parsed.1.is_empty() {
                return parsed;
            }
        }
    }
    // Fallback: UDP connect trick to determine primary outbound LAN IPv4
    let mut physical = Vec::new();
    let mut all_self = BTreeSet::new();
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("192.168.1.1:53").is_ok() {
            if let Ok(SocketAddr::V4(local)) = sock.local_addr() {
                let ip = *local.ip();
                all_self.insert(ip);
                if is_candidate_lan_ipv4(ip) {
                    physical.push((ip, 24));
                }
            }
        }
    }
    (physical, all_self)
}

/// Builds a standard DNS-SD multicast PTR query packet for `_nvstream._tcp.local` and `_piulink._tcp.local`.
pub fn build_mdns_ptr_query_packet() -> Vec<u8> {
    let mut pkt = Vec::with_capacity(96);
    // Header: ID=0, Flags=0, QDCOUNT=2, ANCOUNT=0, NSCOUNT=0, ARCOUNT=0
    pkt.extend_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    for qname in [&["_nvstream", "_tcp", "local"][..], &["_piulink", "_tcp", "local"][..]] {
        for label in qname {
            pkt.push(label.len() as u8);
            pkt.extend_from_slice(label.as_bytes());
        }
        pkt.push(0x00);
        // QTYPE = PTR (12), QCLASS = IN (1) with unicast-response QU bit (0x8001 -> try both multicast/unicast via 0x0001)
        pkt.extend_from_slice(&[0x00, 0x0C, 0x00, 0x01]);
    }
    pkt
}

fn skip_dns_name(pkt: &[u8], mut offset: usize) -> Option<usize> {
    let mut jumps = 0usize;
    loop {
        let len = *pkt.get(offset)?;
        if len == 0 {
            return Some(offset + 1);
        }
        if (len & 0xC0) == 0xC0 {
            // Compression pointer is 2 bytes and terminates name in wire format
            let _ = pkt.get(offset + 1)?;
            return Some(offset + 2);
        }
        if (len & 0xC0) != 0 {
            return None;
        }
        offset = offset.checked_add(1 + len as usize)?;
        jumps += 1;
        if jumps > 64 || offset > pkt.len() {
            return None;
        }
    }
}

/// Extracts `(Ipv4Addr, Vec<u16>)` (`A` records and `SRV` ports) from an mDNS response packet,
/// verifying the packet mentions `_nvstream` or `_piulink` when `require_service_match` is set.
pub fn parse_mdns_response_v4_and_ports(pkt: &[u8], sender_ip: Ipv4Addr) -> Option<(Vec<Ipv4Addr>, Vec<u16>)> {
    if pkt.len() < 12 {
        return None;
    }
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    if (flags & 0x8000) == 0 {
        // Ignore mDNS queries; only process responses (QR == 1)
        return None;
    }
    let haystack_ascii: Vec<u8> = pkt.iter().map(|b| b.to_ascii_lowercase()).collect();
    let mentions_service = haystack_ascii.windows(9).any(|w| w == b"_nvstream")
        || haystack_ascii.windows(8).any(|w| w == b"_piulink");
    if !mentions_service {
        return None;
    }

    let qd = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
    let an = u16::from_be_bytes([pkt[6], pkt[7]]) as usize;
    let ns = u16::from_be_bytes([pkt[8], pkt[9]]) as usize;
    let ar = u16::from_be_bytes([pkt[10], pkt[11]]) as usize;

    let mut off = 12usize;
    for _ in 0..qd {
        off = skip_dns_name(pkt, off)?;
        off = off.checked_add(4)?;
        if off > pkt.len() {
            return None;
        }
    }

    let mut ips = Vec::new();
    let mut ports = Vec::new();
    let total_rr = an.saturating_add(ns).saturating_add(ar).min(128);
    for _ in 0..total_rr {
        if off >= pkt.len() {
            break;
        }
        let Some(after_name) = skip_dns_name(pkt, off) else {
            break;
        };
        if after_name + 10 > pkt.len() {
            break;
        }
        let rtype = u16::from_be_bytes([pkt[after_name], pkt[after_name + 1]]);
        let rdlen = u16::from_be_bytes([pkt[after_name + 8], pkt[after_name + 9]]) as usize;
        let rdata_start = after_name + 10;
        let Some(rdata_end) = rdata_start.checked_add(rdlen) else {
            break;
        };
        if rdata_end > pkt.len() {
            break;
        }
        let rdata = &pkt[rdata_start..rdata_end];
        if rtype == 1 && rdlen == 4 {
            let ip = Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3]);
            if is_candidate_lan_ipv4(ip) && !ips.contains(&ip) {
                ips.push(ip);
            }
        } else if rtype == 33 && rdlen >= 6 {
            let port = u16::from_be_bytes([rdata[4], rdata[5]]);
            if port > 0 && !ports.contains(&port) {
                ports.push(port);
            }
        }
        off = rdata_end;
    }

    if ips.is_empty() && is_candidate_lan_ipv4(sender_ip) {
        ips.push(sender_ip);
    }
    Some((ips, ports))
}

fn browse_mdns_candidates(local_ifaces: &[(Ipv4Addr, u8)], budget: Duration) -> Vec<(Ipv4Addr, u16)> {
    let query = build_mdns_ptr_query_packet();
    let dest = SocketAddr::V4(SocketAddrV4::new(MDNS_MULTICAST_V4, MDNS_PORT));
    let mut sockets = Vec::new();

    if local_ifaces.is_empty() {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
            let _ = sock.set_read_timeout(Some(Duration::from_millis(60)));
            let _ = sock.send_to(&query, dest);
            sockets.push(sock);
        }
    } else {
        for &(iface_ip, _) in local_ifaces.iter().take(4) {
            if let Ok(sock) = UdpSocket::bind(SocketAddrV4::new(iface_ip, 0)) {
                let _ = sock.set_read_timeout(Some(Duration::from_millis(60)));
                let _ = sock.join_multicast_v4(&MDNS_MULTICAST_V4, &iface_ip);
                let _ = sock.send_to(&query, dest);
                sockets.push(sock);
            }
        }
    }

    let deadline = Instant::now() + budget;
    let mut found = Vec::new();
    let mut buf = [0u8; 2048];
    while Instant::now() < deadline && !sockets.is_empty() {
        let mut any_pkt = false;
        for sock in &sockets {
            if let Ok((n, SocketAddr::V4(src))) = sock.recv_from(&mut buf) {
                any_pkt = true;
                if let Some((ips, ports)) = parse_mdns_response_v4_and_ports(&buf[..n], *src.ip()) {
                    let effective_ports = if ports.is_empty() {
                        vec![DEFAULT_HTTP_PORT]
                    } else {
                        ports
                    };
                    for ip in ips {
                        for &p in &effective_ports {
                            if !found.contains(&(ip, p)) {
                                found.push((ip, p));
                            }
                        }
                    }
                }
            }
        }
        if !any_pkt {
            thread::sleep(Duration::from_millis(20));
        }
    }
    found
}

/// Discovers online PiuLink / GameStream hosts on the local area network.
pub fn discover_lan_hosts(
    opts: &DiscoverOptions,
    registry: Option<&ComputerRegistry>,
) -> Vec<DiscoveredLanHost> {
    let target_port = if opts.port == 0 {
        DEFAULT_HTTP_PORT
    } else {
        opts.port
    };
    let (local_ifaces, self_ips) = detect_local_lan_interfaces();
    let self_uid = local_host::local_host_unique_id();

    let arp_map: BTreeMap<Ipv4Addr, Option<String>> = fs::read_to_string("/proc/net/arp")
        .map(|s| parse_proc_net_arp(&s))
        .unwrap_or_default();

    let mdns_budget = opts
        .timeout
        .mul_f32(0.35)
        .clamp(Duration::from_millis(250), Duration::from_millis(600));
    let ifaces_for_mdns = local_ifaces.clone();
    let mdns_handle = thread::spawn(move || browse_mdns_candidates(&ifaces_for_mdns, mdns_budget));

    // Build prioritized probe queue:
    // Priority 1: ARP neighbors & saved LAN IPs (450ms probe timeout)
    // Priority 2: Active physical /24 subnet sweep (180ms probe timeout)
    #[derive(Clone)]
    struct ProbeTask {
        ip: Ipv4Addr,
        port: u16,
        timeout: Duration,
        source: &'static str,
    }

    let mut queued_targets: BTreeSet<(Ipv4Addr, u16)> = BTreeSet::new();
    let mut tasks: Vec<ProbeTask> = Vec::new();

    for (&arp_ip, _) in &arp_map {
        if !opts.include_self && self_ips.contains(&arp_ip) {
            continue;
        }
        if queued_targets.insert((arp_ip, target_port)) {
            tasks.push(ProbeTask {
                ip: arp_ip,
                port: target_port,
                timeout: Duration::from_millis(450),
                source: "arp",
            });
        }
    }

    if let Some(reg) = registry {
        for rec in reg.list() {
            if let Some(addr_str) = rec.preferred_address() {
                if let Ok(ip) = addr_str.trim().parse::<Ipv4Addr>() {
                    if is_candidate_lan_ipv4(ip)
                        && (opts.include_self || !self_ips.contains(&ip))
                        && queued_targets.insert((ip, rec.http_port))
                    {
                        tasks.push(ProbeTask {
                            ip,
                            port: rec.http_port,
                            timeout: Duration::from_millis(450),
                            source: "saved",
                        });
                    }
                }
            }
        }
    }

    let mdns_hits = mdns_handle.join().unwrap_or_default();
    let mut mdns_task_list = Vec::new();
    for (ip, port) in mdns_hits {
        if !opts.include_self && self_ips.contains(&ip) {
            continue;
        }
        if queued_targets.insert((ip, port)) {
            mdns_task_list.push(ProbeTask {
                ip,
                port,
                timeout: Duration::from_millis(500),
                source: "mdns",
            });
        }
        if port != target_port && queued_targets.insert((ip, target_port)) {
            mdns_task_list.push(ProbeTask {
                ip,
                port: target_port,
                timeout: Duration::from_millis(450),
                source: "mdns",
            });
        }
    }
    // Prepend mDNS hits to the very front of the queue
    mdns_task_list.extend(tasks);
    tasks = mdns_task_list;

    // Append active physical /24 subnet sweep (up to 2 physical /24 interfaces)
    let mut swept_subnets: BTreeSet<[u8; 3]> = BTreeSet::new();
    for &(iface_ip, prefix) in &local_ifaces {
        if !(16..=30).contains(&prefix) {
            continue;
        }
        let oct = iface_ip.octets();
        let subnet = [oct[0], oct[1], oct[2]];
        if swept_subnets.len() >= 2 || !swept_subnets.insert(subnet) {
            continue;
        }
        for host_byte in 1u8..=254u8 {
            let candidate = Ipv4Addr::new(subnet[0], subnet[1], subnet[2], host_byte);
            if !opts.include_self && self_ips.contains(&candidate) {
                continue;
            }
            if queued_targets.insert((candidate, target_port)) {
                tasks.push(ProbeTask {
                    ip: candidate,
                    port: target_port,
                    timeout: Duration::from_millis(180),
                    source: "subnet",
                });
            }
        }
    }

    if opts.include_self {
        for &self_ip in &self_ips {
            if is_candidate_lan_ipv4(self_ip) && queued_targets.insert((self_ip, target_port)) {
                tasks.insert(
                    0,
                    ProbeTask {
                        ip: self_ip,
                        port: target_port,
                        timeout: Duration::from_millis(400),
                        source: "local",
                    },
                );
            }
        }
    }

    let deadline = Instant::now() + opts.timeout.max(Duration::from_millis(400));
    let queue = Arc::new(Mutex::new(std::collections::VecDeque::from(tasks)));
    let results: Arc<Mutex<Vec<(Ipv4Addr, &'static str, HostServerSummary)>>> =
        Arc::new(Mutex::new(Vec::new()));

    let worker_count = SUBNET_SWEEP_WORKERS.min(queued_targets.len().max(1));
    let mut handles = Vec::with_capacity(worker_count);
    for _ in 0..worker_count {
        let q_ref = Arc::clone(&queue);
        let res_ref = Arc::clone(&results);
        handles.push(thread::spawn(move || loop {
            if Instant::now() >= deadline {
                break;
            }
            let next_task = {
                let mut g = q_ref.lock().unwrap_or_else(|e| e.into_inner());
                g.pop_front()
            };
            let Some(task) = next_task else {
                break;
            };
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                break;
            }
            let connect_budget = task.timeout.min(rem);
            let ip_str = task.ip.to_string();
            if let Ok(summary) = fetch_server_info(&ip_str, task.port, connect_budget) {
                if let Ok(mut g) = res_ref.lock() {
                    g.push((task.ip, task.source, summary));
                }
            }
        }));
    }
    for h in handles {
        let _ = h.join();
    }

    let mut raw_hits = results
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    raw_hits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.http_port.cmp(&b.2.http_port)));

    let mut seen_uuids = BTreeSet::new();
    let mut seen_endpoints = BTreeSet::new();
    let mut out = Vec::new();

    for (ip, source, summary) in raw_hits {
        let ip_str = ip.to_string();
        if !opts.include_self {
            if local_host::is_self_host_address(&ip_str) {
                continue;
            }
            if let Some(ref local_uid) = self_uid {
                if !summary.unique_id.is_empty()
                    && summary.unique_id.eq_ignore_ascii_case(local_uid)
                {
                    continue;
                }
            }
        }

        let uuid = if !summary.unique_id.trim().is_empty() {
            summary.unique_id.trim().to_string()
        } else {
            format!("lan-{ip_str}-{}", summary.http_port)
        };
        if !seen_uuids.insert(uuid.to_ascii_lowercase()) {
            continue;
        }
        if !seen_endpoints.insert((ip, summary.http_port)) {
            continue;
        }

        let saved_rec = registry.and_then(|reg| {
            reg.get_by_uuid(&uuid)
                .or_else(|| find_host_record(reg, &ip_str, true))
        });
        let already_saved = saved_rec.is_some();
        let paired = saved_rec
            .map(|r| host_primary_action(r) == crate::HostPrimaryAction::FetchAppsOrConnect)
            .unwrap_or(false);

        let mac_address = arp_map
            .get(&ip)
            .and_then(|m| m.clone())
            .or_else(|| saved_rec.and_then(|r| r.mac_address.clone()));

        let name = summary
            .hostname
            .filter(|s| !s.trim().is_empty())
            .or_else(|| saved_rec.map(|r| r.name.clone()))
            .unwrap_or_else(|| format!("Host-{ip_str}"));

        out.push(DiscoveredLanHost {
            uuid,
            name,
            address: ip_str,
            http_port: summary.http_port,
            https_port: summary.https_port,
            companion_port: if summary.companion_port == 0 {
                DEFAULT_COMPANION_PORT
            } else {
                summary.companion_port
            },
            mac_address,
            app_version: summary.app_version,
            paired,
            already_saved,
            source: source.to_string(),
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_net_arp_and_filters_incomplete_or_virtual_entries() {
        let sample = "\
IP address       HW type     Flags       HW address            Mask     Device
192.168.1.8      0x1         0x2         a4:bb:6d:11:22:33     *        wlp1s0
192.168.1.46     0x1         0x2         10:20:30:40:50:60     *        enp3s0
192.168.1.99     0x1         0x0         00:00:00:00:00:00     *        wlp1s0
172.17.0.2       0x1         0x2         02:42:ac:11:00:02     *        docker0
198.18.0.2       0x1         0x2         aa:bb:cc:dd:ee:ff     *        Meta
";
        let parsed = parse_proc_net_arp(sample);
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed.get(&Ipv4Addr::new(192, 168, 1, 8)),
            Some(&Some("A4:BB:6D:11:22:33".to_string()))
        );
        assert_eq!(
            parsed.get(&Ipv4Addr::new(192, 168, 1, 46)),
            Some(&Some("10:20:30:40:50:60".to_string()))
        );
    }

    #[test]
    fn parses_ip_o4_addr_show_excluding_virtual_interfaces() {
        let sample = "\
1: lo    inet 127.0.0.1/8 scope host lo\\       valid_lft forever preferred_lft forever
2: wlp1s0    inet 192.168.1.30/24 brd 192.168.1.255 scope global dynamic noprefixroute wlp1s0
3: tailscale0    inet 100.70.102.126/32 scope global tailscale0
4: docker0    inet 172.17.0.1/16 brd 172.17.255.255 scope global docker0
";
        let (phys, all) = parse_ip_o4_addr_show(sample);
        assert_eq!(phys, vec![(Ipv4Addr::new(192, 168, 1, 30), 24)]);
        assert!(all.contains(&Ipv4Addr::new(127, 0, 0, 1)));
        assert!(all.contains(&Ipv4Addr::new(192, 168, 1, 30)));
    }

    #[test]
    fn builds_and_parses_mdns_nvstream_response_packet() {
        let query = build_mdns_ptr_query_packet();
        assert!(query.len() > 24);
        assert_eq!(&query[4..6], &[0x00, 0x02]); // 2 questions

        // Construct a valid mDNS response (QR=1, ANCOUNT=2: SRV port 48989 + A 192.168.1.46)
        let mut resp = vec![
            0x00, 0x00, 0x84, 0x00, // ID=0, QR=1 AA=1
            0x00, 0x00, // QDCOUNT=0
            0x00, 0x02, // ANCOUNT=2
            0x00, 0x00, 0x00, 0x00,
        ];
        // RR 1: Mac._nvstream._tcp.local SRV 0 0 48989 mac.local
        for lbl in ["Mac", "_nvstream", "_tcp", "local"] {
            resp.push(lbl.len() as u8);
            resp.extend_from_slice(lbl.as_bytes());
        }
        resp.push(0);
        resp.extend_from_slice(&33u16.to_be_bytes()); // SRV
        resp.extend_from_slice(&1u16.to_be_bytes()); // IN
        resp.extend_from_slice(&120u32.to_be_bytes()); // TTL
        let srv_target = b"\x03mac\x05local\x00";
        resp.extend_from_slice(&((6 + srv_target.len()) as u16).to_be_bytes());
        resp.extend_from_slice(&0u16.to_be_bytes()); // priority
        resp.extend_from_slice(&0u16.to_be_bytes()); // weight
        resp.extend_from_slice(&48989u16.to_be_bytes()); // port
        resp.extend_from_slice(srv_target);

        // RR 2: mac.local A 192.168.1.46
        resp.extend_from_slice(srv_target);
        resp.extend_from_slice(&1u16.to_be_bytes()); // A
        resp.extend_from_slice(&1u16.to_be_bytes()); // IN
        resp.extend_from_slice(&120u32.to_be_bytes());
        resp.extend_from_slice(&4u16.to_be_bytes());
        resp.extend_from_slice(&[192, 168, 1, 46]);

        let (ips, ports) =
            parse_mdns_response_v4_and_ports(&resp, Ipv4Addr::new(192, 168, 1, 46)).unwrap();
        assert_eq!(ips, vec![Ipv4Addr::new(192, 168, 1, 46)]);
        assert_eq!(ports, vec![48989]);
    }
}
