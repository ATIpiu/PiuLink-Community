#[cfg(windows)]
use super::disable_udp_connreset;
use super::{ice_debug_log, usable, STUN_PROBE_DELAYS_MS};
#[cfg(not(windows))]
use crate::net_iface::is_global_ipv6;
use crate::SocketBinder;
use rand::RngCore;
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
    sync::Arc,
    time::Duration,
};
use webrtc_ice::candidate::{
    candidate_base::CandidateBaseConfig,
    candidate_server_reflexive::CandidateServerReflexiveConfig,
    Candidate,
};
use webrtc_util::{
    vnet::{interface::Interface, net::Net},
    Conn,
};

pub(super) async fn setup_bound_ipv4(
    iface: &str,
    binder: &SocketBinder,
    stun_host: Option<&str>,
) -> Result<
    Option<(
        tokio::net::UdpSocket,
        Option<IpAddr>,
        Option<(SocketAddr, Option<IpAddr>, u16)>,
    )>,
    String,
> {
    let std_sock =
        std::net::UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("bind direct UDP socket: {e}"))?;
    std_sock
        .set_nonblocking(true)
        .map_err(|e| format!("set nonblocking UDP socket: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if let Err(err) = binder(std_sock.as_raw_fd()) {
            ice_debug_log(&format!(
                "[ICE_DEBUG][bound] v4 binder failed for iface={iface}: {err}"
            ));
            return Err(format!("bind socket to bearer: {err}"));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = binder;
    }
    #[cfg(windows)]
    disable_udp_connreset(&std_sock);

    let tokio_sock =
        tokio::net::UdpSocket::from_std(std_sock).map_err(|e| format!("wrap tokio UDP socket: {e}"))?;
    let local_port = tokio_sock.local_addr().map(|a| a.port()).unwrap_or(0);
    let stun_server = if let Some(host) = stun_host {
        match resolve_stun_ipv4(host, 3478).await {
            Some(addr) => Some(addr),
            None => resolve_stun_ipv4_bound(host, 3478, binder).await,
        }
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
    ice_debug_log(&format!(
        "[ICE_DEBUG][bound-v4] iface={iface} local_port={local_port} stun={stun_server:?} srflx={srflx:?} local_v4={local_v4:?}"
    ));
    let bound_srflx = srflx.map(|addr| (addr, local_v4, local_port));
    Ok(Some((tokio_sock, local_v4, bound_srflx)))
}

#[cfg(unix)]
fn find_bound_ipv6(iface: &str, binder: &SocketBinder) -> Option<Ipv6Addr> {
    if let Net::Ifs(ifs) = Net::new(None) {
        if let Some(entry) = ifs.iter().find(|entry| entry.name() == iface) {
            let mut v6s: Vec<Ipv6Addr> = entry
                .addrs()
                .iter()
                .filter_map(|net_addr| match net_addr.addr() {
                    IpAddr::V6(ip) if usable(IpAddr::V6(ip)) => Some(ip),
                    _ => None,
                })
                .collect();
            v6s.sort_by_key(|ip| u8::from(!is_global_ipv6(*ip)));
            if let Some(ip) = v6s.first().copied() {
                return Some(ip);
            }
        }
    }

    use socket2::{Domain, Protocol, SockAddr, Socket, Type};
    use std::os::fd::AsRawFd;
    for target in [
        SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0x2400, 0x3200, 0, 0, 0, 0, 0, 1),
            53,
            0,
            0,
        )),
        SocketAddr::V6(SocketAddrV6::new(
            Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111),
            53,
            0,
            0,
        )),
    ] {
        let Ok(sock) = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)) else {
            continue;
        };
        let _ = sock.set_only_v6(true);
        let bind_addr = SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, 0, 0, 0));
        if sock.bind(&SockAddr::from(bind_addr)).is_err() {
            continue;
        }
        if binder(sock.as_raw_fd()).is_err() {
            continue;
        }
        if sock.connect(&SockAddr::from(target)).is_err() {
            continue;
        }
        if let Ok(addr) = sock.local_addr() {
            if let Some(SocketAddr::V6(v6)) = addr.as_socket() {
                let ip = *v6.ip();
                if usable(IpAddr::V6(ip)) {
                    return Some(ip);
                }
            }
        }
    }
    None
}

#[cfg(unix)]
pub(super) fn setup_bound_ipv6(iface: &str, binder: &SocketBinder) -> Option<(tokio::net::UdpSocket, Ipv6Addr)> {
    use socket2::{Domain, Protocol, SockAddr, Socket, Type};
    use std::os::fd::AsRawFd;

    let local_v6 = find_bound_ipv6(iface, binder)?;
    let sock = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)).ok()?;
    let _ = sock.set_only_v6(true);
    let bind_addr = SocketAddr::V6(SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, 0, 0, 0));
    sock.bind(&SockAddr::from(bind_addr)).ok()?;
    sock.set_nonblocking(true).ok()?;
    if let Err(err) = binder(sock.as_raw_fd()) {
        ice_debug_log(&format!(
            "[ICE_DEBUG][bound-v6] binder failed for iface={iface}: {err}"
        ));
        return None;
    }
    let std_sock: std::net::UdpSocket = sock.into();
    let tokio_sock = tokio::net::UdpSocket::from_std(std_sock).ok()?;
    ice_debug_log(&format!(
        "[ICE_DEBUG][bound-v6] iface={iface} local_v6={local_v6} port={}",
        tokio_sock.local_addr().map(|a| a.port()).unwrap_or(0)
    ));
    Some((tokio_sock, local_v6))
}

#[cfg(not(unix))]
pub(super) fn setup_bound_ipv6(_iface: &str, _binder: &SocketBinder) -> Option<(tokio::net::UdpSocket, Ipv6Addr)> {
    None
}

pub(super) struct ResilientUdpSocket(pub(super) tokio::net::UdpSocket);

impl ResilientUdpSocket {
    pub(super) fn new(sock: tokio::net::UdpSocket) -> Self {
        crate::transport::tune_udp_media_buffers(&sock);
        Self(sock)
    }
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
                Err(err) => match crate::net_iface::classify_udp_recv_error(&err) {
                    crate::net_iface::UdpRecvErrorClass::Transient => continue,
                    crate::net_iface::UdpRecvErrorClass::NetworkDown => {
                        tokio::time::sleep(crate::net_iface::UDP_RECV_NETWORK_DOWN_BACKOFF).await;
                        continue;
                    }
                    crate::net_iface::UdpRecvErrorClass::Fatal => return Err(err.into()),
                },
            }
        }
    }

    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        loop {
            match self.0.recv_from(buf).await {
                Ok(pair) => return Ok(pair),
                Err(err) => match crate::net_iface::classify_udp_recv_error(&err) {
                    crate::net_iface::UdpRecvErrorClass::Transient => continue,
                    crate::net_iface::UdpRecvErrorClass::NetworkDown => {
                        tokio::time::sleep(crate::net_iface::UDP_RECV_NETWORK_DOWN_BACKOFF).await;
                        continue;
                    }
                    crate::net_iface::UdpRecvErrorClass::Fatal => return Err(err.into()),
                },
            }
        }
    }

    async fn send(&self, buf: &[u8]) -> webrtc_util::Result<usize> {
        match self.0.send(buf).await {
            Ok(n) => Ok(n),
            Err(ref err)
                if !crate::net_iface::is_network_down_udp_send_error(err)
                    && crate::net_iface::is_transient_udp_send_error(err) =>
            {
                Ok(0)
            }
            Err(err) => Err(err.into()),
        }
    }

    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> webrtc_util::Result<usize> {
        match self.0.send_to(buf, target).await {
            Ok(n) => Ok(n),
            Err(ref err)
                if !crate::net_iface::is_network_down_udp_send_error(err)
                    && crate::net_iface::is_transient_udp_send_error(err) =>
            {
                Ok(0)
            }
            Err(err) => Err(err.into()),
        }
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

pub(super) async fn resolve_stun_ipv4(host: &str, port: u16) -> Option<SocketAddr> {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return usable(IpAddr::V4(ip)).then_some(SocketAddr::new(IpAddr::V4(ip), port));
    }
    tokio::net::lookup_host((host, port))
        .await
        .ok()?
        .find(|addr| addr.is_ipv4() && usable(addr.ip()))
}

async fn resolve_stun_ipv4_bound(
    host: &str,
    port: u16,
    binder: &SocketBinder,
) -> Option<SocketAddr> {
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return usable(IpAddr::V4(ip)).then_some(SocketAddr::new(IpAddr::V4(ip), port));
    }
    let std_sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    std_sock.set_nonblocking(true).ok()?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        binder(std_sock.as_raw_fd()).ok()?;
    }
    #[cfg(not(unix))]
    {
        let _ = binder;
    }
    #[cfg(windows)]
    disable_udp_connreset(&std_sock);
    let tokio_sock = tokio::net::UdpSocket::from_std(std_sock).ok()?;
    resolve_ipv4_via_direct_dns(&tokio_sock, host, port).await
}

#[cfg(test)]
use crate::net_iface::{encode_dns_a_query, parse_dns_a_response};

pub(super) async fn resolve_ipv4_via_direct_dns(
    sock: &tokio::net::UdpSocket,
    host: &str,
    port: u16,
) -> Option<SocketAddr> {
    let addr = crate::net_iface::resolve_ipv4_via_direct_dns(sock, host, port).await?;
    ice_debug_log(&format!(
        "[ICE_DEBUG][direct-dns] resolved {host} -> {addr} (bypassed Fake-IP)"
    ));
    Some(addr)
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

pub(super) fn single_ip_net(iface: &str, ip: IpAddr) -> Arc<Net> {
    let mut ifs = Vec::new();
    let mask = match ip {
        IpAddr::V4(_) => Some(SocketAddr::new(Ipv4Addr::new(255, 255, 255, 255).into(), 0)),
        IpAddr::V6(_) => None,
    };
    if let Ok(ipnet) = Interface::convert(SocketAddr::new(ip, 0), mask) {
        ifs.push(Interface::new(iface.to_owned(), vec![ipnet]));
    }
    Arc::new(Net::Ifs(ifs))
}

pub(super) fn ensure_bound_interface_net(iface: &str, preferred_ip: Option<IpAddr>) -> Arc<Net> {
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
                return single_ip_net(iface, IpAddr::V4(chosen));
            }
        }
    }
    if let Some(ip) = preferred_v4 {
        return single_ip_net(iface, IpAddr::V4(ip));
    }
    Arc::new(Net::Ifs(Vec::new()))
}

pub(super) fn marshal_srflx_candidate(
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

pub(super) async fn probe_stun_ipv4(sock: &tokio::net::UdpSocket, server: SocketAddr) -> Option<SocketAddr> {
    probe_stun_ipv4_with_delays(sock, server, STUN_PROBE_DELAYS_MS).await
}

pub(super) async fn probe_stun_ipv4_with_delays(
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
                Ok(Err(ref err)) => match crate::net_iface::classify_udp_recv_error(err) {
                    crate::net_iface::UdpRecvErrorClass::Transient => continue,
                    crate::net_iface::UdpRecvErrorClass::NetworkDown => {
                        tokio::time::sleep(
                            crate::net_iface::UDP_RECV_NETWORK_DOWN_BACKOFF.min(remaining),
                        )
                        .await;
                        continue;
                    }
                    crate::net_iface::UdpRecvErrorClass::Fatal => break,
                },
                Err(_) => break,
            }
        }
    }
    None
}

pub(super) fn parse_stun_binding_response(packet: &[u8], txid: &[u8; 12]) -> Option<SocketAddr> {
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
