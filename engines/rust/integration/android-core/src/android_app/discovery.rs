//! Pure-Rust mDNS discovery (`_nvstream._tcp.local.` & `_piulink._tcp.local.`)
//! for Android, supporting multi-interface LAN multicast and two-step PTR -> SRV -> A resolution.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::Duration;

const MDNS_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_PORT: u16 = 5353;
/// PiuLink Host default HTTP port (NvHTTP.DEFAULT_HTTP_PORT = 48989).
pub const DEFAULT_PIULINK_HTTP_PORT: u16 = 48989;

const QTYPE_A: u16 = 1;
const QTYPE_PTR: u16 = 12;
const QTYPE_SRV: u16 = 33;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredHost {
    pub ip: String,
    pub port: u16,
    pub hostname: String,
}

fn is_usable_lan_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    let is_benchmark_or_fake_ip = octets[0] == 198 && (octets[1] & 0xfe) == 18;
    !ip.is_loopback()
        && !ip.is_unspecified()
        && !ip.is_link_local()
        && !ip.is_multicast()
        && !ip.is_broadcast()
        && !is_benchmark_or_fake_ip
}

fn is_target_service(name: &str) -> bool {
    let lower = name.trim_end_matches('.').to_ascii_lowercase();
    lower.contains("_nvstream._tcp") || lower.contains("_piulink._tcp")
}

fn normalize_dns_name(name: &str) -> String {
    name.trim_end_matches('.').to_ascii_lowercase()
}

fn instance_display_name(instance: &str) -> String {
    let trimmed = instance.trim_end_matches('.');
    for suffix in [
        "._nvstream._tcp.local",
        "._piulink._tcp.local",
        "._nvstream._tcp",
        "._piulink._tcp",
        ".local",
    ] {
        if let Some(prefix) = trimmed.strip_suffix(suffix) {
            if !prefix.is_empty() {
                return prefix.to_string();
            }
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.ends_with(suffix) && trimmed.len() > suffix.len() {
            return trimmed[..trimmed.len() - suffix.len()].to_string();
        }
    }
    trimmed.to_string()
}

fn encode_dns_name(name: &str, out: &mut Vec<u8>) {
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            continue;
        }
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
}

fn build_mdns_query(name: &str, qtype: u16, unicast_response: bool) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(64);
    // Transaction ID=0, Flags=0, QDCOUNT=1, ANCOUNT=0, NSCOUNT=0, ARCOUNT=0
    pkt.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    encode_dns_name(name, &mut pkt);
    // QTYPE, QCLASS = IN (1) | QU bit (0x8000) when unicast_response=true
    let qclass: u16 = if unicast_response { 0x8001 } else { 0x0001 };
    pkt.extend_from_slice(&[
        (qtype >> 8) as u8,
        (qtype & 0xFF) as u8,
        (qclass >> 8) as u8,
        (qclass & 0xFF) as u8,
    ]);
    pkt
}

fn read_dns_name(pkt: &[u8], mut offset: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut jumped = false;
    let mut end_offset = offset;
    let mut hops = 0;

    while offset < pkt.len() && hops < 32 {
        hops += 1;
        let len = pkt[offset];
        if len == 0 {
            if !jumped {
                end_offset = offset + 1;
            }
            return Some((labels.join("."), end_offset));
        }
        if (len & 0xC0) == 0xC0 {
            if offset + 1 >= pkt.len() {
                return None;
            }
            if !jumped {
                end_offset = offset + 2;
                jumped = true;
            }
            let ptr = (((len & 0x3F) as usize) << 8) | (pkt[offset + 1] as usize);
            offset = ptr;
            continue;
        }
        let start = offset + 1;
        let end = start + (len as usize);
        if end > pkt.len() {
            return None;
        }
        if let Ok(label) = std::str::from_utf8(&pkt[start..end]) {
            labels.push(label.to_string());
        }
        offset = end;
    }
    None
}

#[derive(Debug, Clone)]
struct SrvInfo {
    instance_raw: String,
    port: u16,
    target_raw: String,
    target_norm: String,
    sender_ip: Ipv4Addr,
}

#[derive(Debug, Default)]
struct DiscoveryCollector {
    /// normalized instance name -> (raw instance name, sender IP)
    ptrs: HashMap<String, (String, Ipv4Addr)>,
    /// normalized instance name -> SRV info
    srvs: HashMap<String, SrvInfo>,
    /// normalized host target -> list of usable IPv4 addresses
    a_records: HashMap<String, Vec<Ipv4Addr>>,
}

struct PacketFollowups {
    need_srv: Vec<String>,
    need_a: Vec<String>,
}

impl DiscoveryCollector {
    fn ingest_packet(&mut self, pkt: &[u8], sender_ip: Ipv4Addr) -> PacketFollowups {
        let mut followups = PacketFollowups {
            need_srv: Vec::new(),
            need_a: Vec::new(),
        };
        if pkt.len() < 12 {
            return followups;
        }
        // Only process DNS response packets (QR bit = 1).
        if (pkt[2] & 0x80) == 0 {
            return followups;
        }

        let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
        let ancount = u16::from_be_bytes([pkt[6], pkt[7]]) as usize;
        let nscount = u16::from_be_bytes([pkt[8], pkt[9]]) as usize;
        let arcount = u16::from_be_bytes([pkt[10], pkt[11]]) as usize;

        let mut offset = 12;
        for _ in 0..qdcount {
            let Some((_, next)) = read_dns_name(pkt, offset) else {
                return followups;
            };
            offset = next + 4;
            if offset > pkt.len() {
                return followups;
            }
        }

        let mut new_ptrs: Vec<(String, String)> = Vec::new();
        let mut new_srvs: Vec<(String, String)> = Vec::new();

        let total_rr = ancount + nscount + arcount;
        for _ in 0..total_rr {
            let Some((name, next)) = read_dns_name(pkt, offset) else {
                break;
            };
            if next + 10 > pkt.len() {
                break;
            }
            let rtype = u16::from_be_bytes([pkt[next], pkt[next + 1]]);
            let rdlength = u16::from_be_bytes([pkt[next + 8], pkt[next + 9]]) as usize;
            let rdata_start = next + 10;
            let rdata_end = rdata_start + rdlength;
            if rdata_end > pkt.len() {
                break;
            }

            match rtype {
                // PTR
                QTYPE_PTR => {
                    if is_target_service(&name) {
                        if let Some((instance, _)) = read_dns_name(pkt, rdata_start) {
                            if !instance.is_empty() && is_target_service(&instance) {
                                let norm = normalize_dns_name(&instance);
                                self.ptrs
                                    .entry(norm.clone())
                                    .or_insert_with(|| (instance.clone(), sender_ip));
                                new_ptrs.push((norm, instance));
                            }
                        }
                    }
                }
                // SRV
                QTYPE_SRV if rdlength >= 6 => {
                    if is_target_service(&name) {
                        let port = u16::from_be_bytes([pkt[rdata_start + 4], pkt[rdata_start + 5]]);
                        if let Some((target, _)) = read_dns_name(pkt, rdata_start + 6) {
                            let inst_norm = normalize_dns_name(&name);
                            let target_norm = normalize_dns_name(&target);
                            let resolved_port = if port == 0 {
                                DEFAULT_PIULINK_HTTP_PORT
                            } else {
                                port
                            };
                            self.srvs.insert(
                                inst_norm,
                                SrvInfo {
                                    instance_raw: name.clone(),
                                    port: resolved_port,
                                    target_raw: target.clone(),
                                    target_norm: target_norm.clone(),
                                    sender_ip,
                                },
                            );
                            if !target_norm.is_empty() {
                                new_srvs.push((target_norm, target));
                            }
                        }
                    }
                }
                // A
                QTYPE_A if rdlength == 4 => {
                    let ip = Ipv4Addr::new(
                        pkt[rdata_start],
                        pkt[rdata_start + 1],
                        pkt[rdata_start + 2],
                        pkt[rdata_start + 3],
                    );
                    if is_usable_lan_ipv4(ip) {
                        let host_norm = normalize_dns_name(&name);
                        let list = self.a_records.entry(host_norm).or_default();
                        if !list.contains(&ip) {
                            list.push(ip);
                        }
                    }
                }
                _ => {}
            }

            offset = rdata_end;
        }

        for (inst_norm, inst_raw) in new_ptrs {
            if !self.srvs.contains_key(&inst_norm) {
                followups.need_srv.push(inst_raw);
            }
        }
        for (target_norm, target_raw) in new_srvs {
            if !self.a_records.contains_key(&target_norm) {
                followups.need_a.push(target_raw);
            }
        }
        followups
    }

    fn resolve_hosts(&self) -> Vec<DiscoveredHost> {
        let mut results: Vec<DiscoveredHost> = Vec::new();
        let mut seen_keys: HashSet<(String, u16)> = HashSet::new();

        // 1. Resolve all instances that have SRV records.
        for srv in self.srvs.values() {
            let mut ips = self
                .a_records
                .get(&srv.target_norm)
                .cloned()
                .unwrap_or_default();
            if ips.is_empty() && is_usable_lan_ipv4(srv.sender_ip) {
                ips.push(srv.sender_ip);
            }
            let display = {
                let from_target = instance_display_name(&srv.target_raw);
                if !from_target.is_empty() {
                    from_target
                } else {
                    instance_display_name(&srv.instance_raw)
                }
            };
            for ip in ips {
                let ip_str = ip.to_string();
                if seen_keys.insert((ip_str.clone(), srv.port)) {
                    results.push(DiscoveredHost {
                        ip: ip_str.clone(),
                        port: srv.port,
                        hostname: if display.is_empty() {
                            ip_str
                        } else {
                            display.clone()
                        },
                    });
                }
            }
        }

        // 2. Fallback for PTR-only responses that never answered a follow-up SRV query:
        // use DEFAULT_PIULINK_HTTP_PORT (48989) instead of legacy 47989.
        for (inst_norm, (inst_raw, sender_ip)) in &self.ptrs {
            if self.srvs.contains_key(inst_norm) {
                continue;
            }
            if !is_usable_lan_ipv4(*sender_ip) {
                continue;
            }
            let ip_str = sender_ip.to_string();
            if seen_keys.insert((ip_str.clone(), DEFAULT_PIULINK_HTTP_PORT)) {
                let display = instance_display_name(inst_raw);
                results.push(DiscoveredHost {
                    ip: ip_str.clone(),
                    port: DEFAULT_PIULINK_HTTP_PORT,
                    hostname: if display.is_empty() { ip_str } else { display },
                });
            }
        }

        results
    }
}

#[cfg(target_os = "android")]
fn set_multicast_if_v4(sock: &UdpSocket, iface: &Ipv4Addr) {
    let _ = socket2::SockRef::from(sock).set_multicast_if_v4(iface);
}

#[cfg(not(target_os = "android"))]
fn set_multicast_if_v4(_sock: &UdpSocket, _iface: &Ipv4Addr) {}

fn send_on_all_interfaces(sock: &UdpSocket, pkt: &[u8], target: SocketAddrV4, ifaces: &[Ipv4Addr]) {
    if ifaces.is_empty() {
        let _ = sock.send_to(pkt, target);
        return;
    }
    for iface in ifaces {
        set_multicast_if_v4(sock, iface);
        let _ = sock.send_to(pkt, target);
    }
}

/// Runs a single bounded mDNS discovery burst (e.g., 1.2s) and returns all discovered
/// GameStream / PiuLink hosts on the LAN.
pub fn scan_lan_hosts(duration: Duration) -> Vec<DiscoveredHost> {
    let lan_ifaces = local_lan_ipv4_interfaces();
    // Try binding multicast listener on :5353 with SO_REUSEADDR/SO_REUSEPORT first;
    // fall back to ephemeral port with QU bit if :5353 cannot be bound.
    let sock = bind_mdns_socket(&lan_ifaces)
        .or_else(|_| UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)));
    let Ok(sock) = sock else {
        return Vec::new();
    };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(200)));
    let _ = sock.set_multicast_ttl_v4(2);

    let target = SocketAddrV4::new(MDNS_ADDR, MDNS_PORT);
    for svc in ["_nvstream._tcp.local", "_piulink._tcp.local"] {
        let q_qu = build_mdns_query(svc, QTYPE_PTR, true);
        send_on_all_interfaces(&sock, &q_qu, target, &lan_ifaces);
        let q_mc = build_mdns_query(svc, QTYPE_PTR, false);
        send_on_all_interfaces(&sock, &q_mc, target, &lan_ifaces);
    }

    let mut collector = DiscoveryCollector::default();
    let mut queried_srv: HashSet<String> = HashSet::new();
    let mut queried_a: HashSet<String> = HashSet::new();

    let deadline = std::time::Instant::now() + duration;
    let mut buf = [0u8; 4096];
    while std::time::Instant::now() < deadline {
        match sock.recv_from(&mut buf) {
            Ok((n, src)) => {
                let sender_ip = match src {
                    std::net::SocketAddr::V4(v4) => *v4.ip(),
                    _ => Ipv4Addr::UNSPECIFIED,
                };
                let followups = collector.ingest_packet(&buf[..n], sender_ip);
                for inst in followups.need_srv {
                    if queried_srv.insert(normalize_dns_name(&inst)) {
                        let q = build_mdns_query(&inst, QTYPE_SRV, true);
                        send_on_all_interfaces(&sock, &q, target, &lan_ifaces);
                    }
                }
                for host in followups.need_a {
                    if queried_a.insert(normalize_dns_name(&host)) {
                        let q = build_mdns_query(&host, QTYPE_A, true);
                        send_on_all_interfaces(&sock, &q, target, &lan_ifaces);
                    }
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue
            }
            Err(_) => break,
        }
    }
    collector.resolve_hosts()
}

#[cfg(target_os = "android")]
fn local_lan_ipv4_interfaces() -> Vec<Ipv4Addr> {
    let mut addrs = Vec::new();
    if let Ok(ifaces) = getifs::interfaces() {
        for iface in ifaces {
            let name = iface.name().to_ascii_lowercase();
            // Skip loopback, cellular rmnet, and VPN tunnel interfaces for LAN mDNS.
            if name.starts_with("lo")
                || name.starts_with("rmnet")
                || name.starts_with("ccmni")
                || name.starts_with("tun")
                || name.starts_with("tap")
                || name.starts_with("wg")
            {
                continue;
            }
            if let Ok(nets) = iface.ipv4_addrs() {
                for net in nets {
                    let ip = net.addr();
                    if is_usable_lan_ipv4(ip) && !addrs.contains(&ip) {
                        addrs.push(ip);
                    }
                }
            }
        }
    }
    addrs
}

#[cfg(not(target_os = "android"))]
fn local_lan_ipv4_interfaces() -> Vec<Ipv4Addr> {
    Vec::new()
}

#[cfg(target_os = "android")]
fn bind_mdns_socket(lan_ifaces: &[Ipv4Addr]) -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    #[cfg(unix)]
    let _ = s.set_reuse_port(true);
    s.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT).into())?;
    let udp: UdpSocket = s.into();
    let mut joined_any = false;
    for iface in lan_ifaces {
        if udp.join_multicast_v4(&MDNS_ADDR, iface).is_ok() {
            joined_any = true;
        }
    }
    if !joined_any {
        let _ = udp.join_multicast_v4(&MDNS_ADDR, &Ipv4Addr::UNSPECIFIED);
    }
    Ok(udp)
}

#[cfg(not(target_os = "android"))]
fn bind_mdns_socket(_lan_ifaces: &[Ipv4Addr]) -> std::io::Result<UdpSocket> {
    UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_rr(pkt: &mut Vec<u8>, name: &str, rtype: u16, rdata: &[u8]) {
        encode_dns_name(name, pkt);
        pkt.extend_from_slice(&rtype.to_be_bytes());
        pkt.extend_from_slice(&1u16.to_be_bytes()); // CLASS IN
        pkt.extend_from_slice(&120u32.to_be_bytes()); // TTL
        pkt.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        pkt.extend_from_slice(rdata);
    }

    fn build_response(ancount: u16, arcount: u16, records: &[u8]) -> Vec<u8> {
        let mut pkt = Vec::new();
        // ID=0, Flags=0x8400 (QR=1, AA=1), QD=0, AN, NS=0, AR
        pkt.extend_from_slice(&[0, 0, 0x84, 0x00, 0, 0]);
        pkt.extend_from_slice(&ancount.to_be_bytes());
        pkt.extend_from_slice(&[0, 0]);
        pkt.extend_from_slice(&arcount.to_be_bytes());
        pkt.extend_from_slice(records);
        pkt
    }

    #[test]
    fn parses_combined_ptr_srv_a_with_piulink_port_48989() {
        let mut recs = Vec::new();
        let mut ptr_rdata = Vec::new();
        encode_dns_name("MyPC._nvstream._tcp.local", &mut ptr_rdata);
        push_rr(&mut recs, "_nvstream._tcp.local", QTYPE_PTR, &ptr_rdata);

        let mut srv_rdata = vec![0, 0, 0, 0];
        srv_rdata.extend_from_slice(&48989u16.to_be_bytes());
        encode_dns_name("MyPC.local", &mut srv_rdata);
        push_rr(&mut recs, "MyPC._nvstream._tcp.local", QTYPE_SRV, &srv_rdata);

        push_rr(&mut recs, "MyPC.local", QTYPE_A, &[192, 168, 1, 42]);

        let pkt = build_response(1, 2, &recs);
        let mut collector = DiscoveryCollector::default();
        let followups = collector.ingest_packet(&pkt, Ipv4Addr::new(192, 168, 1, 42));
        assert!(followups.need_srv.is_empty());
        assert!(followups.need_a.is_empty());

        let hosts = collector.resolve_hosts();
        assert_eq!(
            hosts,
            vec![DiscoveredHost {
                ip: "192.168.1.42".into(),
                port: 48989,
                hostname: "MyPC".into(),
            }]
        );
    }

    #[test]
    fn two_step_ptr_then_srv_and_a_correlates_across_packets() {
        let mut collector = DiscoveryCollector::default();

        // Packet 1: PTR only (common Windows dnscache / Avahi response)
        let mut ptr_recs = Vec::new();
        let mut ptr_rdata = Vec::new();
        encode_dns_name("StudioPC._nvstream._tcp.local", &mut ptr_rdata);
        push_rr(&mut ptr_recs, "_nvstream._tcp.local", QTYPE_PTR, &ptr_rdata);
        let pkt1 = build_response(1, 0, &ptr_recs);

        let f1 = collector.ingest_packet(&pkt1, Ipv4Addr::new(192, 168, 50, 10));
        assert_eq!(f1.need_srv, vec!["StudioPC._nvstream._tcp.local".to_string()]);
        assert!(f1.need_a.is_empty());

        // Packet 2: SRV only
        let mut srv_recs = Vec::new();
        let mut srv_rdata = vec![0, 0, 0, 0];
        srv_rdata.extend_from_slice(&48989u16.to_be_bytes());
        encode_dns_name("StudioPC.local", &mut srv_rdata);
        push_rr(
            &mut srv_recs,
            "StudioPC._nvstream._tcp.local",
            QTYPE_SRV,
            &srv_rdata,
        );
        let pkt2 = build_response(1, 0, &srv_recs);
        let f2 = collector.ingest_packet(&pkt2, Ipv4Addr::new(192, 168, 50, 10));
        assert!(f2.need_srv.is_empty());
        assert_eq!(f2.need_a, vec!["StudioPC.local".to_string()]);

        // Packet 3: A record
        let mut a_recs = Vec::new();
        push_rr(&mut a_recs, "StudioPC.local", QTYPE_A, &[192, 168, 50, 10]);
        let pkt3 = build_response(1, 0, &a_recs);
        let f3 = collector.ingest_packet(&pkt3, Ipv4Addr::new(192, 168, 50, 10));
        assert!(f3.need_srv.is_empty());
        assert!(f3.need_a.is_empty());

        let hosts = collector.resolve_hosts();
        assert_eq!(
            hosts,
            vec![DiscoveredHost {
                ip: "192.168.50.10".into(),
                port: 48989,
                hostname: "StudioPC".into(),
            }]
        );
    }

    #[test]
    fn ptr_only_fallback_defaults_to_48989_not_47989() {
        let mut collector = DiscoveryCollector::default();
        let mut ptr_recs = Vec::new();
        let mut ptr_rdata = Vec::new();
        encode_dns_name("WorkPC._nvstream._tcp.local", &mut ptr_rdata);
        push_rr(&mut ptr_recs, "_nvstream._tcp.local", QTYPE_PTR, &ptr_rdata);
        let pkt = build_response(1, 0, &ptr_recs);

        collector.ingest_packet(&pkt, Ipv4Addr::new(10, 0, 0, 5));
        let hosts = collector.resolve_hosts();
        assert_eq!(
            hosts,
            vec![DiscoveredHost {
                ip: "10.0.0.5".into(),
                port: 48989,
                hostname: "WorkPC".into(),
            }]
        );
    }

    #[test]
    fn ignores_mdns_query_packets_with_qr_zero() {
        let query = build_mdns_query("_nvstream._tcp.local", QTYPE_PTR, true);
        let mut collector = DiscoveryCollector::default();
        collector.ingest_packet(&query, Ipv4Addr::new(192, 168, 1, 99));
        assert!(collector.resolve_hosts().is_empty());
    }
}
