//! Pure-Rust mDNS discovery (`_nvstream._tcp.local.` & `_piulink._tcp.local.`)
//! for Android, replacing Java `JmDNS` and `NsdManagerDiscoveryAgent`.

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::Duration;

const MDNS_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_PORT: u16 = 5353;

#[derive(Debug, Clone)]
pub struct DiscoveredHost {
    pub ip: String,
    pub port: u16,
    pub hostname: String,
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

fn build_mdns_ptr_query(service: &str, unicast_response: bool) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(64);
    // Transaction ID=0, Flags=0, QDCOUNT=1, ANCOUNT=0, NSCOUNT=0, ARCOUNT=0
    pkt.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    encode_dns_name(service, &mut pkt);
    // QTYPE = PTR (12), QCLASS = IN (1) | QU bit (0x8000) when unicast_response=true
    let qclass: u16 = if unicast_response { 0x8001 } else { 0x0001 };
    pkt.extend_from_slice(&[0, 12, (qclass >> 8) as u8, (qclass & 0xFF) as u8]);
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

fn parse_mdns_response(pkt: &[u8], sender_ip: Ipv4Addr) -> Vec<DiscoveredHost> {
    if pkt.len() < 12 {
        return Vec::new();
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
    let ancount = u16::from_be_bytes([pkt[6], pkt[7]]) as usize;
    let nscount = u16::from_be_bytes([pkt[8], pkt[9]]) as usize;
    let arcount = u16::from_be_bytes([pkt[10], pkt[11]]) as usize;

    let mut offset = 12;
    for _ in 0..qdcount {
        let Some((_, next)) = read_dns_name(pkt, offset) else {
            return Vec::new();
        };
        offset = next + 4;
        if offset > pkt.len() {
            return Vec::new();
        }
    }

    let mut srv_port: Option<u16> = None;
    let mut srv_target: Option<String> = None;
    let mut a_ips: Vec<Ipv4Addr> = Vec::new();
    let mut relevant = false;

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

        let lower = name.to_ascii_lowercase();
        if lower.contains("_nvstream._tcp") || lower.contains("_piulink._tcp") {
            relevant = true;
        }

        match rtype {
            // SRV
            33 if rdlength >= 6 => {
                let port = u16::from_be_bytes([pkt[rdata_start + 4], pkt[rdata_start + 5]]);
                if let Some((target, _)) = read_dns_name(pkt, rdata_start + 6) {
                    if lower.contains("_nvstream._tcp") || lower.contains("_piulink._tcp") {
                        srv_port = Some(port);
                        srv_target = Some(target);
                        relevant = true;
                    }
                }
            }
            // A
            1 if rdlength == 4 => {
                let ip = Ipv4Addr::new(
                    pkt[rdata_start],
                    pkt[rdata_start + 1],
                    pkt[rdata_start + 2],
                    pkt[rdata_start + 3],
                );
                if !ip.is_loopback() && !ip.is_unspecified() {
                    a_ips.push(ip);
                }
            }
            _ => {}
        }

        offset = rdata_end;
    }

    if !relevant {
        return Vec::new();
    }

    let port = srv_port.unwrap_or(47989);
    let hostname = srv_target
        .map(|s| s.trim_end_matches(".local").to_string())
        .unwrap_or_else(|| sender_ip.to_string());

    let mut ips = a_ips;
    if ips.is_empty() && !sender_ip.is_loopback() && !sender_ip.is_unspecified() {
        ips.push(sender_ip);
    }

    ips.into_iter()
        .map(|ip| DiscoveredHost {
            ip: ip.to_string(),
            port,
            hostname: hostname.clone(),
        })
        .collect()
}

/// Runs a single bounded mDNS discovery burst (e.g., 1.5s) and returns all discovered
/// GameStream / PiuLink hosts on the LAN.
pub fn scan_lan_hosts(duration: Duration) -> Vec<DiscoveredHost> {
    let mut results: Vec<DiscoveredHost> = Vec::new();
    // Try binding multicast listener on :5353 with SO_REUSEADDR first; fall back to ephemeral port with QU bit
    let sock = bind_mdns_socket().or_else(|_| UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)));
    let Ok(sock) = sock else {
        return results;
    };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = sock.set_multicast_ttl_v4(2);

    let target = SocketAddrV4::new(MDNS_ADDR, MDNS_PORT);
    for svc in ["_nvstream._tcp.local", "_piulink._tcp.local"] {
        let q_qu = build_mdns_ptr_query(svc, true);
        let _ = sock.send_to(&q_qu, target);
        let q_mc = build_mdns_ptr_query(svc, false);
        let _ = sock.send_to(&q_mc, target);
    }

    let deadline = std::time::Instant::now() + duration;
    let mut buf = [0u8; 2048];
    while std::time::Instant::now() < deadline {
        match sock.recv_from(&mut buf) {
            Ok((n, src)) => {
                let sender_ip = match src {
                    std::net::SocketAddr::V4(v4) => *v4.ip(),
                    _ => Ipv4Addr::UNSPECIFIED,
                };
                for host in parse_mdns_response(&buf[..n], sender_ip) {
                    if !results
                        .iter()
                        .any(|r| r.ip == host.ip && r.port == host.port)
                    {
                        results.push(host);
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
    results
}

#[cfg(target_os = "android")]
fn bind_mdns_socket() -> std::io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    #[cfg(unix)]
    let _ = s.set_reuse_port(true);
    s.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT).into())?;
    let udp: UdpSocket = s.into();
    let _ = udp.join_multicast_v4(&MDNS_ADDR, &Ipv4Addr::UNSPECIFIED);
    Ok(udp)
}

#[cfg(not(target_os = "android"))]
fn bind_mdns_socket() -> std::io::Result<UdpSocket> {
    UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))
}
