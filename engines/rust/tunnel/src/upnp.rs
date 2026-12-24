use crate::transport::UdpSocketFactory;
use rand::{Rng, RngCore};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::net::UdpSocket;

const DEFAULT_LEASE_SECS: u32 = 3600;
const PORTMAP_TOTAL_TIMEOUT: Duration = Duration::from_millis(3000);
const UPNP_HTTP_TIMEOUT: Duration = Duration::from_millis(1500);
const SSDP_INITIAL_WAIT: Duration = Duration::from_millis(1100);
const SSDP_COLLECT_WINDOW: Duration = Duration::from_millis(150);
const SSDP_RETRY_AFTER: Duration = Duration::from_millis(350);
const NAT_PMP_TIMEOUT: Duration = Duration::from_millis(900);
const NAT_PMP_RETRY_AFTER: Duration = Duration::from_millis(300);
const PCP_TIMEOUT: Duration = Duration::from_millis(900);
const PCP_RETRY_AFTER: Duration = Duration::from_millis(300);

const SSDP_ST_IGD2: &str = "urn:schemas-upnp-org:device:InternetGatewayDevice:2";
const SSDP_ST_IGD1: &str = "urn:schemas-upnp-org:device:InternetGatewayDevice:1";
const SSDP_ST_ALL: &str = "ssdp:all";

const URN_WAN_IP_CONN_2: &str = "urn:schemas-upnp-org:service:WANIPConnection:2";
const URN_WAN_IP_CONN_1: &str = "urn:schemas-upnp-org:service:WANIPConnection:1";
const URN_WAN_PPP_CONN_1: &str = "urn:schemas-upnp-org:service:WANPPPConnection:1";
const URN_LEGACY_WAN_IP_CONN_1: &str = "urn:dslforum-org:service:WANIPConnection:1";
const URN_LEGACY_WAN_PPP_CONN_1: &str = "urn:dslforum-org:service:WANPPPConnection:1";

#[derive(Debug)]
enum LeaseCleanup {
    UpnpIgd {
        control_url: String,
        service_type: String,
        external_port: u16,
    },
    Pcp {
        target: SocketAddr,
        local_ip: Ipv4Addr,
        internal_port: u16,
        nonce: [u8; 12],
    },
    NatPmp {
        target: SocketAddr,
        local_ip: Ipv4Addr,
        internal_port: u16,
    },
}

#[derive(Debug)]
struct UpnpLeaseGuard(LeaseCleanup);

impl Drop for UpnpLeaseGuard {
    fn drop(&mut self) {
        match &self.0 {
            LeaseCleanup::UpnpIgd {
                control_url,
                service_type,
                external_port,
            } => {
                let control_url = control_url.clone();
                let service_type = service_type.clone();
                let external_port = *external_port;
                let _ = std::thread::Builder::new()
                    .name("piulink-upnp-cleanup".into())
                    .spawn(move || {
                        delete_upnp_port_mapping(&control_url, &service_type, external_port);
                    });
            }
            LeaseCleanup::Pcp {
                target,
                local_ip,
                internal_port,
                nonce,
            } => {
                delete_pcp_mapping(*target, *local_ip, *internal_port, *nonce);
            }
            LeaseCleanup::NatPmp {
                target,
                local_ip,
                internal_port,
            } => {
                delete_nat_pmp_mapping(*target, *local_ip, *internal_port);
            }
        }
    }
}

fn delete_upnp_port_mapping(control_url: &str, service_type: &str, external_port: u16) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_millis(800)))
        .build()
        .into();
    let soap_body = format!(
        r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:DeletePortMapping xmlns:u="{service_type}"><NewRemoteHost></NewRemoteHost><NewExternalPort>{external_port}</NewExternalPort><NewProtocol>UDP</NewProtocol></u:DeletePortMapping></s:Body></s:Envelope>"#
    );
    let _ = agent
        .post(control_url)
        .header("Connection", "close")
        .header("Content-Type", "text/xml; charset=\"utf-8\"")
        .header("SOAPAction", &format!("\"{service_type}#DeletePortMapping\""))
        .send(soap_body.as_bytes());
}

fn delete_pcp_mapping(
    target: SocketAddr,
    local_ip: Ipv4Addr,
    internal_port: u16,
    nonce: [u8; 12],
) {
    let Ok(sock) = std::net::UdpSocket::bind(SocketAddr::from((local_ip, 0))) else {
        return;
    };
    let mut req = [0u8; 60];
    req[0] = 2; // PCP version 2
    req[1] = 1; // MAP opcode
    // lifetime = 0 deletes the mapping (RFC 6887 §15.1)
    req[18] = 0xff;
    req[19] = 0xff;
    req[20..24].copy_from_slice(&local_ip.octets());
    req[24..36].copy_from_slice(&nonce);
    req[36] = 17; // UDP
    req[40..42].copy_from_slice(&internal_port.to_be_bytes());
    req[54] = 0xff;
    req[55] = 0xff;
    let _ = sock.send_to(&req, target);
}

fn delete_nat_pmp_mapping(target: SocketAddr, local_ip: Ipv4Addr, internal_port: u16) {
    let Ok(sock) = std::net::UdpSocket::bind(SocketAddr::from((local_ip, 0))) else {
        return;
    };
    let mut req = [0u8; 12];
    req[0] = 0; // version
    req[1] = 1; // UDP MAP
    req[4..6].copy_from_slice(&internal_port.to_be_bytes());
    // external port = 0, lifetime = 0 deletes the mapping (RFC 6886 §3.4)
    let _ = sock.send_to(&req, target);
}

#[derive(Clone, Debug)]
pub struct UpnpLease {
    pub external: SocketAddr,
    pub protocol: &'static str,
    _cleanup: Option<Arc<UpnpLeaseGuard>>,
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    let is_cgnat = a == 100 && (64..=127).contains(&b);
    let is_benchmark_or_fake = a == 198 && matches!(b, 18 | 19);
    !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_unspecified()
        && !ip.is_link_local()
        && !ip.is_multicast()
        && !ip.is_broadcast()
        && a < 240
        && !is_cgnat
        && !is_benchmark_or_fake
}

fn same_lan_origin(url_str: &str, expected_ip: Ipv4Addr) -> Option<String> {
    let parsed = url::Url::parse(url_str).ok()?;
    if parsed.scheme() != "http" {
        return None;
    }
    match parsed.host()? {
        url::Host::Ipv4(ip) if ip == expected_ip => Some(parsed.to_string()),
        _ => None,
    }
}

pub async fn try_map_port(
    factory: &dyn UdpSocketFactory,
    local_ip: Ipv4Addr,
    internal_port: u16,
) -> Option<UpnpLease> {
    if factory.is_simulated() {
        return factory
            .try_sim_upnp_map(local_ip, internal_port)
            .map(|external| UpnpLease {
                external,
                protocol: "sim-upnp",
                _cleanup: None,
            });
    }

    let gw = factory.default_gateway_v4();

    tokio::time::timeout(PORTMAP_TOTAL_TIMEOUT, async move {
        let pcp_fut = async {
            if let Some(gw_ip) = gw {
                try_pcp(gw_ip, local_ip, internal_port).await
            } else {
                None
            }
        };
        let pmp_fut = async {
            if let Some(gw_ip) = gw {
                try_nat_pmp(gw_ip, local_ip, internal_port).await
            } else {
                None
            }
        };
        let upnp_fut =
            tokio::task::spawn_blocking(move || try_upnp_igd(gw, local_ip, internal_port));

        tokio::pin!(pcp_fut, pmp_fut, upnp_fut);

        // Race all three standard port mapping protocols concurrently.
        let mut pcp_done = false;
        let mut pmp_done = false;
        let mut upnp_done = false;

        loop {
            if pcp_done && pmp_done && upnp_done {
                return None;
            }
            tokio::select! {
                res = &mut pcp_fut, if !pcp_done => {
                    pcp_done = true;
                    if let Some(lease) = res { return Some(lease); }
                }
                res = &mut pmp_fut, if !pmp_done => {
                    pmp_done = true;
                    if let Some(lease) = res { return Some(lease); }
                }
                res = &mut upnp_fut, if !upnp_done => {
                    upnp_done = true;
                    if let Ok(Some(lease)) = res { return Some(lease); }
                }
            }
        }
    })
    .await
    .ok()
    .flatten()
}

fn bind_upnp_tokio_udp(local_ip: Ipv4Addr) -> Option<UdpSocket> {
    let std_sock = std::net::UdpSocket::bind(SocketAddr::from((local_ip, 0))).ok()?;
    crate::net_iface::disable_udp_connreset(&std_sock);
    std_sock.set_nonblocking(true).ok()?;
    UdpSocket::from_std(std_sock).ok()
}

async fn try_nat_pmp(gw: Ipv4Addr, local_ip: Ipv4Addr, internal_port: u16) -> Option<UpnpLease> {
    try_nat_pmp_on_target(SocketAddr::new(IpAddr::V4(gw), 5351), local_ip, internal_port).await
}

async fn try_nat_pmp_on_target(
    target: SocketAddr,
    local_ip: Ipv4Addr,
    internal_port: u16,
) -> Option<UpnpLease> {
    let sock = bind_upnp_tokio_udp(local_ip)?;

    // Pipeline external address request and UDP MAP request back-to-back on the
    // same socket so both replies arrive in a single RTT.
    let ext_req = [0u8, 0u8];
    let mut map_req = [0u8; 12];
    map_req[0] = 0; // version
    map_req[1] = 1; // UDP MAP
    map_req[4..6].copy_from_slice(&internal_port.to_be_bytes());
    map_req[6..8].copy_from_slice(&internal_port.to_be_bytes());
    map_req[8..12].copy_from_slice(&DEFAULT_LEASE_SECS.to_be_bytes());

    sock.send_to(&ext_req, target).await.ok()?;
    sock.send_to(&map_req, target).await.ok()?;

    let deadline = tokio::time::Instant::now() + NAT_PMP_TIMEOUT;
    let retry_at = tokio::time::Instant::now() + NAT_PMP_RETRY_AFTER;
    let mut retried = false;
    let mut buf = [0u8; 64];
    let mut got_ext_ip: Option<Ipv4Addr> = None;
    let mut got_ext_port: Option<u16> = None;

    for _ in 0..32 {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        let step_deadline = if !retried && now < retry_at {
            retry_at.min(deadline)
        } else {
            deadline
        };
        let (n, src) = match tokio::time::timeout_at(step_deadline, sock.recv_from(&mut buf)).await {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) if crate::net_iface::is_transient_udp_recv_error(&err) => {
                if crate::net_iface::is_network_down_udp_error(&err) {
                    tokio::time::sleep(crate::net_iface::UDP_RECV_NETWORK_DOWN_BACKOFF).await;
                }
                continue;
            }
            Ok(Err(_)) => break,
            Err(_) => {
                if !retried && tokio::time::Instant::now() < deadline {
                    retried = true;
                    if got_ext_ip.is_none() {
                        let _ = sock.send_to(&ext_req, target).await;
                    }
                    if got_ext_port.is_none() {
                        let _ = sock.send_to(&map_req, target).await;
                    }
                    continue;
                }
                break;
            }
        };
        if src != target || n < 4 || buf[0] != 0 {
            continue;
        }
        let result_code = u16::from_be_bytes([buf[2], buf[3]]);
        if result_code != 0 {
            return None;
        }
        match buf[1] {
            128 if n >= 12 => {
                let ext_ip = Ipv4Addr::new(buf[8], buf[9], buf[10], buf[11]);
                if !is_public_ipv4(ext_ip) {
                    return None;
                }
                got_ext_ip = Some(ext_ip);
            }
            129 if n >= 16 => {
                let resp_internal = u16::from_be_bytes([buf[8], buf[9]]);
                if resp_internal != internal_port {
                    continue;
                }
                let ext_port = u16::from_be_bytes([buf[10], buf[11]]);
                let lifetime = u32::from_be_bytes([buf[12], buf[13], buf[14], buf[15]]);
                if ext_port == 0 || lifetime == 0 {
                    return None;
                }
                got_ext_port = Some(ext_port);
            }
            _ => continue,
        }

        if let (Some(ext_ip), Some(ext_port)) = (got_ext_ip, got_ext_port) {
            return Some(UpnpLease {
                external: SocketAddr::new(IpAddr::V4(ext_ip), ext_port),
                protocol: "nat-pmp",
                _cleanup: Some(Arc::new(UpnpLeaseGuard(LeaseCleanup::NatPmp {
                    target,
                    local_ip,
                    internal_port,
                }))),
            });
        }
    }

    None
}

async fn try_pcp(gw: Ipv4Addr, local_ip: Ipv4Addr, internal_port: u16) -> Option<UpnpLease> {
    try_pcp_on_target(SocketAddr::new(IpAddr::V4(gw), 5351), local_ip, internal_port).await
}

async fn try_pcp_on_target(
    target: SocketAddr,
    local_ip: Ipv4Addr,
    internal_port: u16,
) -> Option<UpnpLease> {
    let sock = bind_upnp_tokio_udp(local_ip)?;

    let mut req = [0u8; 60];
    req[0] = 2; // PCP version 2
    req[1] = 1; // MAP opcode
    req[4..8].copy_from_slice(&DEFAULT_LEASE_SECS.to_be_bytes());
    // Client IPv4-mapped IPv6 ::ffff:a.b.c.d at [8..24]
    req[18] = 0xff;
    req[19] = 0xff;
    req[20..24].copy_from_slice(&local_ip.octets());
    // Mapping nonce [24..36]
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce);
    req[24..36].copy_from_slice(&nonce);
    req[36] = 17; // UDP
    req[40..42].copy_from_slice(&internal_port.to_be_bytes());
    req[42..44].copy_from_slice(&internal_port.to_be_bytes());
    // Suggested external IPv4-mapped ::ffff:0.0.0.0 [44..60]
    req[54] = 0xff;
    req[55] = 0xff;

    sock.send_to(&req, target).await.ok()?;
    let deadline = tokio::time::Instant::now() + PCP_TIMEOUT;
    let retry_at = tokio::time::Instant::now() + PCP_RETRY_AFTER;
    let mut retried = false;
    let mut resp = [0u8; 96];

    for _ in 0..32 {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        let step_deadline = if !retried && now < retry_at {
            retry_at.min(deadline)
        } else {
            deadline
        };
        let (n, src) = match tokio::time::timeout_at(step_deadline, sock.recv_from(&mut resp)).await {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) if crate::net_iface::is_transient_udp_recv_error(&err) => {
                if crate::net_iface::is_network_down_udp_error(&err) {
                    tokio::time::sleep(crate::net_iface::UDP_RECV_NETWORK_DOWN_BACKOFF).await;
                }
                continue;
            }
            Ok(Err(_)) => return None,
            Err(_) => {
                if !retried && tokio::time::Instant::now() < deadline {
                    retried = true;
                    let _ = sock.send_to(&req, target).await;
                    continue;
                }
                return None;
            }
        };
        if src != target || n < 60 || resp[0] != 2 || resp[1] != 0x81 || resp[24..36] != nonce {
            continue;
        }
        if resp[3] != 0 {
            return None;
        }
        let lifetime = u32::from_be_bytes([resp[4], resp[5], resp[6], resp[7]]);
        let ext_port = u16::from_be_bytes([resp[42], resp[43]]);
        if lifetime == 0
            || ext_port == 0
            || resp[44..56] != [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff]
        {
            return None;
        }
        let ext_ip = Ipv4Addr::new(resp[56], resp[57], resp[58], resp[59]);
        if !is_public_ipv4(ext_ip) {
            return None;
        }
        return Some(UpnpLease {
            external: SocketAddr::new(IpAddr::V4(ext_ip), ext_port),
            protocol: "pcp",
            _cleanup: Some(Arc::new(UpnpLeaseGuard(LeaseCleanup::Pcp {
                target,
                local_ip,
                internal_port,
                nonce,
            }))),
        });
    }

    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SsdpDiscovery {
    location: String,
    router_ip: Ipv4Addr,
    usn: String,
    st: String,
}

impl SsdpDiscovery {
    fn rank(&self) -> u8 {
        let has = |needle: &str| {
            self.usn.to_ascii_lowercase().contains(needle)
                || self.st.to_ascii_lowercase().contains(needle)
        };
        if has("internetgatewaydevice:2") {
            0
        } else if has("internetgatewaydevice:1") {
            1
        } else if has("wanipconnection:2") {
            2
        } else if has("wanipconnection:1") || has("wanpppconnection:1") {
            3
        } else {
            4
        }
    }
}

fn parse_ssdp_response(text: &str, src_ip: Ipv4Addr) -> Option<SsdpDiscovery> {
    if !src_ip.is_private() {
        return None;
    }
    let mut location = None;
    let mut usn = String::new();
    let mut st = String::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if key.eq_ignore_ascii_case("location") {
            if let Some(validated) = same_lan_origin(val, src_ip) {
                location = Some(validated);
            }
        } else if key.eq_ignore_ascii_case("usn") {
            usn = val.to_owned();
        } else if key.eq_ignore_ascii_case("st") {
            st = val.to_owned();
        }
    }
    Some(SsdpDiscovery {
        location: location?,
        router_ip: src_ip,
        usn,
        st,
    })
}

fn dedup_and_sort_ssdp(
    mut discoveries: Vec<SsdpDiscovery>,
    gw: Option<Ipv4Addr>,
) -> Vec<SsdpDiscovery> {
    discoveries.sort_by(|a, b| {
        a.rank()
            .cmp(&b.rank())
            .then_with(|| (Some(a.router_ip) != gw).cmp(&(Some(b.router_ip) != gw)))
            .then_with(|| a.location.cmp(&b.location))
    });
    let mut deduped: Vec<SsdpDiscovery> = Vec::with_capacity(discoveries.len());
    for d in discoveries {
        if !deduped.iter().any(|existing| existing.location == d.location) {
            deduped.push(d);
        }
    }
    deduped
}

fn build_msearch_packet(st: &str) -> String {
    format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {st}\r\n\r\n"
    )
}

fn should_start_ssdp_collect(disc: &SsdpDiscovery, gw: Option<Ipv4Addr>) -> bool {
    // Do not let non-IGD LAN devices (smart TVs, printers, NAS, speakers) replying
    // quickly to `ssdp:all` clamp the discovery window before the router responds.
    disc.rank() <= 3 || gw == Some(disc.router_ip)
}

fn try_upnp_igd(
    gw: Option<Ipv4Addr>,
    local_ip: Ipv4Addr,
    internal_port: u16,
) -> Option<UpnpLease> {
    let sock = std::net::UdpSocket::bind(SocketAddr::from((local_ip, 0))).ok()?;
    crate::net_iface::disable_udp_connreset(&sock);
    let ssdp_targets = [SSDP_ST_IGD2, SSDP_ST_IGD1, SSDP_ST_ALL];

    // Send unicast M-SEARCH to the default gateway first to punch through host
    // firewalls (Windows/macOS) and support LANs where multicast is blocked.
    if let Some(gw_ip) = gw {
        let gw_target = SocketAddr::new(IpAddr::V4(gw_ip), 1900);
        for st in ssdp_targets {
            let msg = build_msearch_packet(st);
            let _ = sock.send_to(msg.as_bytes(), gw_target);
        }
    }

    // Then multicast to 239.255.255.250:1900 for strict-UPnP devices.
    for st in ssdp_targets {
        let msg = build_msearch_packet(st);
        let _ = sock.send_to(msg.as_bytes(), "239.255.255.250:1900");
    }

    let start = Instant::now();
    let initial_deadline = start + SSDP_INITIAL_WAIT;
    let retry_at = start + SSDP_RETRY_AFTER;
    let mut retried_unicast = false;
    let mut collect_deadline: Option<Instant> = None;
    let mut buf = [0u8; 2048];
    let mut discoveries = Vec::new();

    while discoveries.len() < 32 {
        let now = Instant::now();
        let deadline = collect_deadline.unwrap_or(initial_deadline);
        if now >= deadline {
            break;
        }
        let step_deadline = if collect_deadline.is_none() && !retried_unicast && gw.is_some() && now < retry_at {
            retry_at.min(deadline)
        } else {
            deadline
        };
        let Some(remaining) = step_deadline.checked_duration_since(now) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        sock.set_read_timeout(Some(remaining)).ok()?;
        let (n, src) = match sock.recv_from(&mut buf) {
            Ok(pair) => pair,
            Err(err)
                if err.kind() == std::io::ErrorKind::TimedOut
                    || err.kind() == std::io::ErrorKind::WouldBlock =>
            {
                if collect_deadline.is_none() && !retried_unicast {
                    retried_unicast = true;
                    if let Some(gw_ip) = gw {
                        let gw_target = SocketAddr::new(IpAddr::V4(gw_ip), 1900);
                        for st in [SSDP_ST_IGD2, SSDP_ST_IGD1] {
                            let msg = build_msearch_packet(st);
                            let _ = sock.send_to(msg.as_bytes(), gw_target);
                        }
                    }
                    continue;
                }
                break;
            }
            Err(err)
                if crate::net_iface::is_transient_udp_recv_error(&err)
                    && Instant::now() < deadline =>
            {
                if crate::net_iface::is_network_down_udp_error(&err) {
                    std::thread::sleep(crate::net_iface::UDP_RECV_NETWORK_DOWN_BACKOFF);
                }
                continue;
            }
            Err(_) => break,
        };
        let IpAddr::V4(src_ip) = src.ip() else {
            continue;
        };
        let text = String::from_utf8_lossy(&buf[..n]);
        if let Some(disc) = parse_ssdp_response(&text, src_ip) {
            let triggers_collect = should_start_ssdp_collect(&disc, gw);
            discoveries.push(disc);
            if triggers_collect && collect_deadline.is_none() {
                collect_deadline = Some(Instant::now() + SSDP_COLLECT_WINDOW);
            }
        }
    }

    let discoveries = dedup_and_sort_ssdp(discoveries, gw);
    if discoveries.is_empty() {
        return None;
    }

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(UPNP_HTTP_TIMEOUT))
        .build()
        .into();

    for disc in discoveries {
        let Ok(desc_res) = agent
            .get(&disc.location)
            .header("Connection", "close")
            .call()
        else {
            continue;
        };
        if desc_res.status() != 200 {
            continue;
        }
        const MAX_IGD_DESC_BYTES: u64 = 256 * 1024;
        let Ok(desc_xml) = desc_res
            .into_body()
            .into_with_config()
            .limit(MAX_IGD_DESC_BYTES + 1)
            .read_to_string()
        else {
            continue;
        };
        if desc_xml.len() as u64 > MAX_IGD_DESC_BYTES {
            eprintln!("upnp: device description exceeded 256 KiB limit at {}", disc.location);
            continue;
        }

        let services = find_igd_services(&desc_xml);
        if services.is_empty() {
            continue;
        }
        let base = extract_xml_tag(&desc_xml, "URLBase");
        let base_url = base
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&disc.location);

        for svc in services {
            let Some(raw_control_url) = resolve_relative_url(base_url, &svc.control_url) else {
                continue;
            };
            let Some(control_url) = same_lan_origin(&raw_control_url, disc.router_ip) else {
                continue;
            };

            // Query external IP first so we never create (or leak permanent)
            // mappings on CGNAT / private / disconnected WAN services.
            let Some(ext_ip) = get_external_ip(&agent, &control_url, &svc.service_type) else {
                continue;
            };
            if !is_public_ipv4(ext_ip) {
                continue;
            }

            if let Some(ext_port) = map_port_with_retries(
                &svc.service_type,
                internal_port,
                pick_random_unprivileged_port,
                |action, req_ext_port, lease_secs| {
                    send_port_mapping_soap(
                        &agent,
                        &control_url,
                        &svc.service_type,
                        action,
                        req_ext_port,
                        internal_port,
                        local_ip,
                        lease_secs,
                    )
                },
            ) {
                return Some(UpnpLease {
                    external: SocketAddr::new(IpAddr::V4(ext_ip), ext_port),
                    protocol: "upnp-igd",
                    _cleanup: Some(Arc::new(UpnpLeaseGuard(LeaseCleanup::UpnpIgd {
                        control_url,
                        service_type: svc.service_type,
                        external_port: ext_port,
                    }))),
                });
            }
        }
    }

    None
}

fn is_allowed_upnp_service_type(service_type: &str) -> bool {
    matches!(
        service_type,
        "urn:schemas-upnp-org:service:WANIPConnection:1"
            | "urn:schemas-upnp-org:service:WANIPConnection:2"
            | "urn:schemas-upnp-org:service:WANPPPConnection:1"
    )
}

fn get_external_ip(agent: &ureq::Agent, control_url: &str, service_type: &str) -> Option<Ipv4Addr> {
    if !is_allowed_upnp_service_type(service_type) {
        return None;
    }
    let ip_soap = format!(
        r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:GetExternalIPAddress xmlns:u="{service_type}"></u:GetExternalIPAddress></s:Body></s:Envelope>"#
    );
    let ip_res = agent
        .post(control_url)
        .header("Connection", "close")
        .header("Content-Type", "text/xml; charset=\"utf-8\"")
        .header(
            "SOAPAction",
            &format!("\"{service_type}#GetExternalIPAddress\""),
        )
        .send(ip_soap.as_bytes())
        .ok()?;
    if ip_res.status() != 200 {
        return None;
    }
    let ip_xml = ip_res
        .into_body()
        .into_with_config()
        .limit(16 * 1024)
        .read_to_string()
        .ok()?;
    extract_xml_tag(&ip_xml, "NewExternalIPAddress")?
        .trim()
        .parse()
        .ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SoapMappingAction {
    AddAnyPortMapping,
    AddPortMapping,
}

impl SoapMappingAction {
    fn as_str(self) -> &'static str {
        match self {
            SoapMappingAction::AddAnyPortMapping => "AddAnyPortMapping",
            SoapMappingAction::AddPortMapping => "AddPortMapping",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SoapCallResult {
    Mapped(u16),
    Error(Option<u16>),
}

#[allow(clippy::too_many_arguments)]
fn send_port_mapping_soap(
    agent: &ureq::Agent,
    control_url: &str,
    service_type: &str,
    action: SoapMappingAction,
    external_port: u16,
    internal_port: u16,
    local_ip: Ipv4Addr,
    lease_secs: u32,
) -> SoapCallResult {
    let action_name = action.as_str();
    let soap_body = format!(
        r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:{action_name} xmlns:u="{service_type}"><NewRemoteHost></NewRemoteHost><NewExternalPort>{external_port}</NewExternalPort><NewProtocol>UDP</NewProtocol><NewInternalPort>{internal_port}</NewInternalPort><NewInternalClient>{local_ip}</NewInternalClient><NewEnabled>1</NewEnabled><NewPortMappingDescription>PiuLink</NewPortMappingDescription><NewLeaseDuration>{lease_secs}</NewLeaseDuration></u:{action_name}></s:Body></s:Envelope>"#
    );
    let Ok(res) = agent
        .post(control_url)
        .header("Connection", "close")
        .header("Content-Type", "text/xml; charset=\"utf-8\"")
        .header("SOAPAction", &format!("\"{service_type}#{action_name}\""))
        .send(soap_body.as_bytes())
    else {
        return SoapCallResult::Error(None);
    };

    let status = res.status();
    let body = match res
        .into_body()
        .into_with_config()
        .limit(16 * 1024)
        .read_to_string()
    {
        Ok(body) => body,
        Err(err) => {
            eprintln!("upnp: failed reading SOAP response body (status {status}): {err}");
            return SoapCallResult::Error(None);
        }
    };

    if status == 200 {
        return match action {
            SoapMappingAction::AddAnyPortMapping => {
                let reserved = extract_xml_tag(&body, "NewReservedPort")
                    .and_then(|s| s.trim().parse::<u16>().ok())
                    .filter(|&p| p != 0)
                    .unwrap_or(external_port);
                SoapCallResult::Mapped(reserved)
            }
            SoapMappingAction::AddPortMapping => SoapCallResult::Mapped(external_port),
        };
    }

    SoapCallResult::Error(parse_soap_error_code(&body))
}

fn pick_random_unprivileged_port(exclude: u16) -> u16 {
    let mut rng = rand::thread_rng();
    for _ in 0..8 {
        let p = rng.gen_range(1024..=65535);
        if p != exclude {
            return p;
        }
    }
    if exclude == 65535 {
        1024
    } else {
        exclude.saturating_add(1).max(1024)
    }
}

fn map_port_with_retries<F, R>(
    service_type: &str,
    internal_port: u16,
    mut pick_random_port: R,
    mut call_soap: F,
) -> Option<u16>
where
    F: FnMut(SoapMappingAction, u16, u32) -> SoapCallResult,
    R: FnMut(u16) -> u16,
{
    let initial_port = if internal_port < 1024 {
        pick_random_port(internal_port)
    } else {
        internal_port
    };

    let is_wan_ip_v2 = service_type.trim().eq_ignore_ascii_case(URN_WAN_IP_CONN_2);
    if is_wan_ip_v2 {
        match call_soap(
            SoapMappingAction::AddAnyPortMapping,
            initial_port,
            DEFAULT_LEASE_SECS,
        ) {
            SoapCallResult::Mapped(port) if port != 0 => return Some(port),
            SoapCallResult::Error(Some(725 | 402)) => {
                if let SoapCallResult::Mapped(port) =
                    call_soap(SoapMappingAction::AddAnyPortMapping, initial_port, 0)
                {
                    if port != 0 {
                        return Some(port);
                    }
                }
            }
            _ => {}
        }
    }

    let mut ext_port = initial_port;
    let mut lease_secs = DEFAULT_LEASE_SECS;
    let mut retried_permanent = false;
    let mut conflict_retries = 0u8;

    loop {
        match call_soap(SoapMappingAction::AddPortMapping, ext_port, lease_secs) {
            SoapCallResult::Mapped(port) if port != 0 => return Some(port),
            SoapCallResult::Mapped(_) => return None,
            SoapCallResult::Error(Some(725 | 402)) if !retried_permanent => {
                retried_permanent = true;
                lease_secs = 0;
            }
            SoapCallResult::Error(Some(718)) if conflict_retries < 2 => {
                conflict_retries += 1;
                ext_port = pick_random_port(ext_port);
            }
            SoapCallResult::Error(_) => return None,
        }
    }
}

fn parse_soap_error_code(xml: &str) -> Option<u16> {
    extract_xml_tag(xml, "errorCode")?.trim().parse::<u16>().ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct IgdService {
    service_type: String,
    control_url: String,
    priority: u8,
}

fn igd_service_priority(service_type: &str) -> Option<u8> {
    let st = service_type.trim();
    if st.eq_ignore_ascii_case(URN_WAN_IP_CONN_2) {
        Some(0)
    } else if st.eq_ignore_ascii_case(URN_WAN_IP_CONN_1) {
        Some(1)
    } else if st.eq_ignore_ascii_case(URN_WAN_PPP_CONN_1) {
        Some(2)
    } else if st.eq_ignore_ascii_case(URN_LEGACY_WAN_IP_CONN_1) {
        Some(3)
    } else if st.eq_ignore_ascii_case(URN_LEGACY_WAN_PPP_CONN_1) {
        Some(4)
    } else {
        let lower = st.to_ascii_lowercase();
        if lower.contains("wanipconnection") || lower.contains("wanpppconnection") {
            Some(5)
        } else {
            None
        }
    }
}

fn find_igd_services(xml: &str) -> Vec<IgdService> {
    let mut services = Vec::new();
    let mut pos = 0usize;

    while pos < xml.len() {
        let Some(rel_lt) = xml[pos..].find('<') else {
            break;
        };
        let lt = pos + rel_lt;
        let rest = &xml[lt + 1..];
        if rest.starts_with("!--") {
            let Some(end_rel) = rest[3..].find("-->") else {
                break;
            };
            pos = lt + 1 + 3 + end_rel + 3;
            continue;
        }
        if rest.starts_with("![CDATA[") {
            let Some(end_rel) = rest[8..].find("]]>") else {
                break;
            };
            pos = lt + 1 + 8 + end_rel + 3;
            continue;
        }
        let Some(gt_rel) = rest.find('>') else {
            break;
        };
        let tag_header = &rest[..gt_rel];
        let name_end = tag_header
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(tag_header.len());
        let full_name = &tag_header[..name_end];
        let local_name = full_name.rsplit(':').next().unwrap_or(full_name);

        if !rest.starts_with('/')
            && !tag_header.trim_end().ends_with('/')
            && local_name.eq_ignore_ascii_case("service")
        {
            let content_start = lt + 1 + gt_rel + 1;
            let mut close_search = content_start;
            let mut block_end = None;
            while let Some(close_rel) = xml[close_search..].find("</") {
                let close_pos = close_search + close_rel;
                let close_rest = &xml[close_pos + 2..];
                let Some(close_gt) = close_rest.find('>') else {
                    break;
                };
                let close_name = close_rest[..close_gt].trim();
                let close_local = close_name.rsplit(':').next().unwrap_or(close_name);
                if close_local.eq_ignore_ascii_case("service") {
                    block_end = Some((close_pos, close_pos + 2 + close_gt + 1));
                    break;
                }
                close_search = close_pos + 2;
            }

            let Some((end_idx, next_pos)) = block_end else {
                break;
            };
            let block = &xml[content_start..end_idx];
            if let (Some(st), Some(ctrl)) = (
                extract_xml_tag(block, "serviceType"),
                extract_xml_tag(block, "controlURL"),
            ) {
                let st_trimmed = st.trim();
                let ctrl_trimmed = unescape_xml_basic(ctrl.trim());
                if !ctrl_trimmed.is_empty() {
                    if let Some(priority) = igd_service_priority(st_trimmed) {
                        let candidate = IgdService {
                            service_type: st_trimmed.to_owned(),
                            control_url: ctrl_trimmed,
                            priority,
                        };
                        if !services.contains(&candidate) {
                            services.push(candidate);
                        }
                    }
                }
            }
            pos = next_pos;
        } else {
            pos = lt + 1 + gt_rel + 1;
        }
    }

    services.sort_by_key(|s| s.priority);
    services
}

fn unescape_xml_basic(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let bytes = xml.as_bytes();
    let tag_bytes = tag.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let Some(rel_lt) = xml[i..].find('<') else {
            break;
        };
        let lt = i + rel_lt;
        let rest = &xml[lt + 1..];
        if rest.starts_with("!--") {
            let Some(end_rel) = rest[3..].find("-->") else {
                break;
            };
            i = lt + 1 + 3 + end_rel + 3;
            continue;
        }
        if rest.starts_with("![CDATA[") {
            let Some(end_rel) = rest[8..].find("]]>") else {
                break;
            };
            i = lt + 1 + 8 + end_rel + 3;
            continue;
        }
        if rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('!') {
            i = lt + 1;
            continue;
        }
        let Some(gt_rel) = rest.find('>') else {
            break;
        };
        let tag_header = &rest[..gt_rel];
        let is_self_closing = tag_header.trim_end().ends_with('/');
        let name_end = tag_header
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(tag_header.len());
        let full_name = &tag_header[..name_end];
        let local_name = full_name.rsplit(':').next().unwrap_or(full_name);

        if local_name.as_bytes().eq_ignore_ascii_case(tag_bytes) {
            if is_self_closing {
                return Some(String::new());
            }
            let content_start = lt + 1 + gt_rel + 1;
            let mut search = content_start;
            while let Some(close_rel) = xml[search..].find("</") {
                let close_pos = search + close_rel;
                let close_rest = &xml[close_pos + 2..];
                let Some(close_gt) = close_rest.find('>') else {
                    break;
                };
                let close_name = close_rest[..close_gt].trim();
                let close_local = close_name.rsplit(':').next().unwrap_or(close_name);
                if close_local.as_bytes().eq_ignore_ascii_case(tag_bytes) {
                    return Some(xml[content_start..close_pos].to_owned());
                }
                search = close_pos + 2;
            }
            return None;
        }
        i = lt + 1 + gt_rel + 1;
    }
    None
}

fn resolve_relative_url(base: &str, rel: &str) -> Option<String> {
    let target = url::Url::parse(base).ok()?.join(rel).ok()?;
    matches!(target.scheme(), "http" | "https").then(|| target.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_endpoint_is_relative_to_its_description_or_base() {
        for (base, path, expected) in [
            (
                "http://192.0.2.1/igd/device.xml",
                "control",
                "http://192.0.2.1/igd/control",
            ),
            (
                "http://192.0.2.1/igd/device.xml",
                "/control",
                "http://192.0.2.1/control",
            ),
            (
                "http://192.0.2.1/igd/",
                "../wan/control",
                "http://192.0.2.1/wan/control",
            ),
        ] {
            assert_eq!(resolve_relative_url(base, path).as_deref(), Some(expected));
        }
    }

    #[test]
    fn find_igd_services_orders_by_priority_and_supports_tr064() {
        // Simulates a Chinese ONT / optical modem putting TR069/IPTV/legacy services first.
        let xml = r#"
        <root>
          <device>
            <serviceList>
              <service>
                <serviceType>urn:schemas-upnp-org:service:Layer3Forwarding:1</serviceType>
                <controlURL>/ctl/L3F</controlURL>
              </service>
              <service>
                <serviceType>urn:dslforum-org:service:WANPPPConnection:1</serviceType>
                <controlURL>/ctl/tr064_ppp</controlURL>
              </service>
              <service>
                <serviceType>urn:dslforum-org:service:WANIPConnection:1</serviceType>
                <controlURL>/ctl/tr064_ip</controlURL>
              </service>
              <service>
                <serviceType>urn:schemas-upnp-org:service:WANPPPConnection:1</serviceType>
                <controlURL>/ctl/ppp1</controlURL>
              </service>
              <service>
                <serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType>
                <controlURL>/ctl/ip1</controlURL>
              </service>
              <service>
                <serviceType>urn:schemas-upnp-org:service:WANIPConnection:2</serviceType>
                <controlURL>/ctl/ip2</controlURL>
              </service>
            </serviceList>
          </device>
        </root>"#;

        let services = find_igd_services(xml);
        let ordered: Vec<(&str, &str)> = services
            .iter()
            .map(|s| (s.service_type.as_str(), s.control_url.as_str()))
            .collect();
        assert_eq!(
            ordered,
            vec![
                (URN_WAN_IP_CONN_2, "/ctl/ip2"),
                (URN_WAN_IP_CONN_1, "/ctl/ip1"),
                (URN_WAN_PPP_CONN_1, "/ctl/ppp1"),
                (URN_LEGACY_WAN_IP_CONN_1, "/ctl/tr064_ip"),
                (URN_LEGACY_WAN_PPP_CONN_1, "/ctl/tr064_ppp"),
            ]
        );
    }

    #[test]
    fn parse_soap_error_code_extracts_standard_and_namespaced_faults() {
        let fault_725 = r#"<?xml version="1.0"?>
        <s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/">
          <s:Body>
            <s:Fault>
              <faultcode>s:Client</faultcode>
              <faultstring>UPnPError</faultstring>
              <detail>
                <UPnPError xmlns="urn:schemas-upnp-org:control-1-0">
                  <errorCode>725</errorCode>
                  <errorDescription>OnlyPermanentLeasesSupported</errorDescription>
                </UPnPError>
              </detail>
            </s:Fault>
          </s:Body>
        </s:Envelope>"#;
        assert_eq!(parse_soap_error_code(fault_725), Some(725));

        let fault_ns = r#"<detail><u:UPnPError><u:errorCode xmlns:u="urn:x"> 402 </u:errorCode></u:UPnPError></detail>"#;
        assert_eq!(parse_soap_error_code(fault_ns), Some(402));

        assert_eq!(parse_soap_error_code("<ok>done</ok>"), None);
    }

    #[test]
    fn permanent_lease_fallback_on_725_and_402() {
        for err_code in [725u16, 402u16] {
            let mut calls = Vec::new();
            let mapped = map_port_with_retries(
                URN_WAN_IP_CONN_1,
                41234,
                |_| 55555,
                |action, ext_port, lease| {
                    calls.push((action, ext_port, lease));
                    if lease != 0 {
                        SoapCallResult::Error(Some(err_code))
                    } else {
                        SoapCallResult::Mapped(ext_port)
                    }
                },
            );
            assert_eq!(mapped, Some(41234));
            assert_eq!(
                calls,
                vec![
                    (SoapMappingAction::AddPortMapping, 41234, DEFAULT_LEASE_SECS),
                    (SoapMappingAction::AddPortMapping, 41234, 0),
                ]
            );
        }
    }

    #[test]
    fn wan_ip_v2_prefers_add_any_port_mapping_and_retries_permanent_on_725() {
        let mut calls = Vec::new();
        let mapped = map_port_with_retries(
            URN_WAN_IP_CONN_2,
            41234,
            |_| 55555,
            |action, ext_port, lease| {
                calls.push((action, ext_port, lease));
                if lease != 0 {
                    SoapCallResult::Error(Some(725))
                } else {
                    SoapCallResult::Mapped(51820)
                }
            },
        );
        assert_eq!(mapped, Some(51820));
        assert_eq!(
            calls,
            vec![
                (
                    SoapMappingAction::AddAnyPortMapping,
                    41234,
                    DEFAULT_LEASE_SECS
                ),
                (SoapMappingAction::AddAnyPortMapping, 41234, 0),
            ]
        );
    }

    #[test]
    fn conflict_718_retries_up_to_two_times_with_random_ports() {
        let mut random_ports = vec![30001u16, 40002u16, 50003u16].into_iter();
        let mut calls = Vec::new();

        // Succeeds on the 2nd retry (3rd attempt total).
        let mapped = map_port_with_retries(
            URN_WAN_PPP_CONN_1,
            41234,
            |_| random_ports.next().unwrap(),
            |action, ext_port, lease| {
                calls.push((action, ext_port, lease));
                if calls.len() < 3 {
                    SoapCallResult::Error(Some(718))
                } else {
                    SoapCallResult::Mapped(ext_port)
                }
            },
        );
        assert_eq!(mapped, Some(40002));
        assert_eq!(
            calls,
            vec![
                (SoapMappingAction::AddPortMapping, 41234, DEFAULT_LEASE_SECS),
                (SoapMappingAction::AddPortMapping, 30001, DEFAULT_LEASE_SECS),
                (SoapMappingAction::AddPortMapping, 40002, DEFAULT_LEASE_SECS),
            ]
        );

        // Fails after 2 conflict retries (3 attempts total).
        let mut random_ports = vec![30001u16, 40002u16, 50003u16].into_iter();
        let mut attempts = 0usize;
        let failed = map_port_with_retries(
            URN_WAN_PPP_CONN_1,
            41234,
            |_| random_ports.next().unwrap(),
            |_, _, _| {
                attempts += 1;
                SoapCallResult::Error(Some(718))
            },
        );
        assert_eq!(failed, None);
        assert_eq!(attempts, 3);
    }

    #[test]
    fn ssdp_dedup_prefers_igd2_over_igd1_and_validates_private_origin() {
        let gw = Ipv4Addr::new(192, 168, 1, 1);
        let pkt_igd1 = "HTTP/1.1 200 OK\r\nLOCATION: http://192.168.1.1:5000/rootDesc.xml\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\nUSN: uuid:router::urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n\r\n";
        let pkt_igd2 = "HTTP/1.1 200 OK\r\nLOCATION: http://192.168.1.1:5000/igd2.xml\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:2\r\nUSN: uuid:router::urn:schemas-upnp-org:device:InternetGatewayDevice:2\r\n\r\n";
        let pkt_igd2_dup = "HTTP/1.1 200 OK\r\nLOCATION: http://192.168.1.1:5000/igd2.xml\r\nST: ssdp:all\r\nUSN: uuid:router::upnp:rootdevice\r\n\r\n";
        let pkt_ssrf = "HTTP/1.1 200 OK\r\nLOCATION: http://169.254.169.254/latest/meta-data/\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:2\r\n\r\n";

        assert!(parse_ssdp_response(pkt_ssrf, gw).is_none());
        assert!(parse_ssdp_response(pkt_igd2, Ipv4Addr::new(8, 8, 8, 8)).is_none());

        let list = vec![
            parse_ssdp_response(pkt_igd1, gw).unwrap(),
            parse_ssdp_response(pkt_igd2_dup, gw).unwrap(),
            parse_ssdp_response(pkt_igd2, gw).unwrap(),
        ];
        let sorted = dedup_and_sort_ssdp(list, Some(gw));
        assert_eq!(sorted.len(), 2);
        assert_eq!(sorted[0].location, "http://192.168.1.1:5000/igd2.xml");
        assert_eq!(sorted[0].rank(), 0);
        assert_eq!(sorted[1].location, "http://192.168.1.1:5000/rootDesc.xml");
        assert_eq!(sorted[1].rank(), 1);
    }

    #[tokio::test]
    async fn nat_pmp_pipelines_ext_addr_and_map_in_single_rtt() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server.local_addr().unwrap();

        let srv_task = tokio::spawn(async move {
            let mut buf = [0u8; 64];
            let mut got_ext = false;
            let mut got_map = false;
            let mut client_addr = None;
            let mut internal_port = 0u16;
            let mut lifetime = 0u32;

            while !(got_ext && got_map) {
                let (n, src) = server.recv_from(&mut buf).await.unwrap();
                client_addr = Some(src);
                if n == 2 && buf[0] == 0 && buf[1] == 0 {
                    got_ext = true;
                } else if n == 12 && buf[0] == 0 && buf[1] == 1 {
                    got_map = true;
                    internal_port = u16::from_be_bytes([buf[4], buf[5]]);
                    lifetime = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]);
                }
            }
            assert_eq!(lifetime, DEFAULT_LEASE_SECS);
            let dst = client_addr.unwrap();

            // Reply out-of-order (MAP first, then ext_addr) to verify loop handles either order.
            let mut map_resp = [0u8; 16];
            map_resp[0] = 0;
            map_resp[1] = 129;
            map_resp[8..10].copy_from_slice(&internal_port.to_be_bytes());
            map_resp[10..12].copy_from_slice(&54321u16.to_be_bytes());
            map_resp[12..16].copy_from_slice(&DEFAULT_LEASE_SECS.to_be_bytes());
            server.send_to(&map_resp, dst).await.unwrap();

            let mut ext_resp = [0u8; 12];
            ext_resp[0] = 0;
            ext_resp[1] = 128;
            ext_resp[8..12].copy_from_slice(&[203, 0, 113, 42]);
            server.send_to(&ext_resp, dst).await.unwrap();
        });

        let lease = try_nat_pmp_on_target(server_addr, Ipv4Addr::LOCALHOST, 41234)
            .await
            .expect("pipelined NAT-PMP should succeed");
        assert_eq!(lease.protocol, "nat-pmp");
        assert_eq!(lease.external, SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 42)), 54321));
        srv_task.await.unwrap();
    }

    #[test]
    fn ssdp_collect_ignores_non_igd_non_gateway_devices() {
        let gw = Ipv4Addr::new(192, 168, 1, 1);
        let tv = SsdpDiscovery {
            location: "http://192.168.1.55:8080/dlna.xml".to_owned(),
            router_ip: Ipv4Addr::new(192, 168, 1, 55),
            usn: "uuid:tv::urn:schemas-upnp-org:device:MediaRenderer:1".to_owned(),
            st: "ssdp:all".to_owned(),
        };
        let router_root = SsdpDiscovery {
            location: "http://192.168.1.1:5000/rootDesc.xml".to_owned(),
            router_ip: gw,
            usn: "uuid:gw::upnp:rootdevice".to_owned(),
            st: "ssdp:all".to_owned(),
        };
        let igd2_other = SsdpDiscovery {
            location: "http://192.168.1.2:5000/igd2.xml".to_owned(),
            router_ip: Ipv4Addr::new(192, 168, 1, 2),
            usn: "uuid:gw2::urn:schemas-upnp-org:device:InternetGatewayDevice:2".to_owned(),
            st: SSDP_ST_IGD2.to_owned(),
        };
        assert!(!should_start_ssdp_collect(&tv, Some(gw)));
        assert!(should_start_ssdp_collect(&router_root, Some(gw)));
        assert!(should_start_ssdp_collect(&igd2_other, Some(gw)));
        assert!(SSDP_INITIAL_WAIT >= Duration::from_millis(1000));
        assert!(SSDP_COLLECT_WINDOW >= Duration::from_millis(100));
    }

    #[test]
    fn xml_tag_skips_comments_and_unescapes_control_url_and_case_insensitive_service() {
        let xml = r#"
        <root>
          <!-- <NewExternalIPAddress>100.64.0.1</NewExternalIPAddress>
          <service>
            <serviceType>urn:schemas-upnp-org:service:WANIPConnection:2</serviceType>
            <controlURL>/ctl/commented-out</controlURL>
          </service> -->
          <NewExternalIPAddress>203.0.113.7</NewExternalIPAddress>
          <device>
            <serviceList>
              <service>
                <serviceType>urn:custom:service:wanipconnection:1</serviceType>
                <controlURL>/ctl/control?svc=wan&amp;v=1</controlURL>
              </service>
            </serviceList>
          </device>
        </root>"#;
        assert_eq!(
            extract_xml_tag(xml, "NewExternalIPAddress").as_deref(),
            Some("203.0.113.7")
        );
        let svcs = find_igd_services(xml);
        assert_eq!(svcs.len(), 1);
        assert_eq!(svcs[0].control_url, "/ctl/control?svc=wan&v=1");
        assert_eq!(svcs[0].priority, 5);
    }

    #[tokio::test]
    async fn pcp_ignores_stray_and_bad_nonce_packets_and_validates_rfc6887() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server.local_addr().unwrap();

        let srv_task = tokio::spawn(async move {
            let mut req = [0u8; 96];
            let (n, dst) = server.recv_from(&mut req).await.unwrap();
            assert_eq!(n, 60);
            assert_eq!(req[0], 2);
            assert_eq!(req[1], 1);
            assert_eq!(req[36], 17); // UDP
            let internal_port = u16::from_be_bytes([req[40], req[41]]);
            assert_eq!(internal_port, 41234);
            let nonce = &req[24..36];

            // 1) Send a short garbage packet that must be ignored.
            server.send_to(&[2u8, 0x81, 0, 0], dst).await.unwrap();

            // 2) Send a valid-length response with a wrong nonce that must be ignored.
            let mut bad = [0u8; 60];
            bad[0] = 2;
            bad[1] = 0x81;
            bad[4..8].copy_from_slice(&3600u32.to_be_bytes());
            bad[24..36].fill(0xaa);
            bad[42..44].copy_from_slice(&55555u16.to_be_bytes());
            bad[54] = 0xff;
            bad[55] = 0xff;
            bad[56..60].copy_from_slice(&[203, 0, 113, 9]);
            server.send_to(&bad, dst).await.unwrap();

            // 3) Send the real RFC 6887 MAP response matching nonce.
            let mut ok = [0u8; 60];
            ok[0] = 2;
            ok[1] = 0x81;
            ok[3] = 0;
            ok[4..8].copy_from_slice(&3600u32.to_be_bytes());
            ok[24..36].copy_from_slice(nonce);
            ok[36] = 17;
            ok[40..42].copy_from_slice(&internal_port.to_be_bytes());
            ok[42..44].copy_from_slice(&51234u16.to_be_bytes());
            ok[54] = 0xff;
            ok[55] = 0xff;
            ok[56..60].copy_from_slice(&[203, 0, 113, 99]);
            server.send_to(&ok, dst).await.unwrap();
        });

        let lease = try_pcp_on_target(server_addr, Ipv4Addr::LOCALHOST, 41234)
            .await
            .expect("PCP should ignore stray/bad-nonce packets and succeed");
        assert_eq!(lease.protocol, "pcp");
        assert_eq!(
            lease.external,
            SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 99)), 51234)
        );
        srv_task.await.unwrap();
    }

    #[tokio::test]
    async fn pcp_lease_drop_sends_lifetime_zero_delete() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server.local_addr().unwrap();

        let srv_task = tokio::spawn(async move {
            let mut req = [0u8; 96];
            let (n, dst) = server.recv_from(&mut req).await.unwrap();
            assert_eq!(n, 60);
            let nonce: [u8; 12] = req[24..36].try_into().unwrap();
            let internal_port = u16::from_be_bytes([req[40], req[41]]);
            let mut ok = [0u8; 60];
            ok[0] = 2;
            ok[1] = 0x81;
            ok[4..8].copy_from_slice(&3600u32.to_be_bytes());
            ok[24..36].copy_from_slice(&nonce);
            ok[36] = 17;
            ok[40..42].copy_from_slice(&internal_port.to_be_bytes());
            ok[42..44].copy_from_slice(&51235u16.to_be_bytes());
            ok[54] = 0xff;
            ok[55] = 0xff;
            ok[56..60].copy_from_slice(&[203, 0, 113, 99]);
            server.send_to(&ok, dst).await.unwrap();

            // Wait for the RAII Drop cleanup packet with lifetime = 0 and matching nonce.
            let (dn, _) = tokio::time::timeout(Duration::from_secs(2), server.recv_from(&mut req))
                .await
                .expect("expected PCP delete packet on lease drop")
                .unwrap();
            assert_eq!(dn, 60);
            assert_eq!(req[0], 2);
            assert_eq!(req[1], 1);
            assert_eq!(u32::from_be_bytes([req[4], req[5], req[6], req[7]]), 0);
            assert_eq!(&req[24..36], &nonce);
            assert_eq!(u16::from_be_bytes([req[40], req[41]]), internal_port);
        });

        let lease = try_pcp_on_target(server_addr, Ipv4Addr::LOCALHOST, 41235)
            .await
            .expect("PCP map should succeed");
        drop(lease);
        srv_task.await.unwrap();
    }
}
