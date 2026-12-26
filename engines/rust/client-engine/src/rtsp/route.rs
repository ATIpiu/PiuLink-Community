use std::io;
use std::net::SocketAddr;

pub(super) fn is_private_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback() || v6.is_unique_local() || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

pub(super) fn is_virtual_overlay_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            // CGNAT / Tailscale (100.64.0.0/10), EasyTier (10.126.126.0/24),
            // ZeroTier (10.144.0.0/16), OpenVPN default (10.8.0.0/16),
            // WireGuard common default (10.66.66.0/24), Clash/TUN fake-ip (198.18.0.0/15).
            (a == 100 && (b & 0xc0) == 64)
                || (a == 10 && b == 126 && c == 126)
                || (a == 10 && b == 144)
                || (a == 10 && b == 8)
                || (a == 10 && b == 66 && c == 66)
                || (a == 198 && (b == 18 || b == 19))
        }
        std::net::IpAddr::V6(v6) => {
            let segs = v6.segments();
            // Tailscale ULA (fd7a:115c:a1e0::/48)
            segs[..3] == [0xfd7a, 0x115c, 0xa1e0]
        }
    }
}

pub(crate) fn is_local_lan_route(streaming_remotely: i32, ip: std::net::IpAddr) -> bool {
    match streaming_remotely {
        0 => is_private_ip(ip) && !is_virtual_overlay_ip(ip) && !ip.is_loopback(),
        1 => false,
        _ => is_private_ip(ip) && !is_virtual_overlay_ip(ip) && !ip.is_loopback(),
    }
}

// This policy is narrower than the general decoder transport. Apple clients
// select it only for a direct, certificate-verified GameStream connection.
pub(crate) fn direct_lan_route(address: &str, http_port: u16, https_port: u16) -> bool {
    http_port > 5
        && http_port.checked_add(21).is_some()
        && https_port == http_port - 5
        && address
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_private())
}

pub(crate) fn verified_lan_route(
    address: &str,
    http_port: u16,
    https_port: u16,
    session_url: &str,
) -> bool {
    if !direct_lan_route(address, http_port, https_port)
        || session_url.bytes().any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
        || session_url.contains(['?', '#', '\\'])
    {
        return false;
    }

    let Some(authority_and_path) = session_url.strip_prefix("rtspenc://") else {
        return false;
    };
    let authority = authority_and_path.split('/').next().unwrap_or_default();
    let Some((host, port)) = authority.split_once(':') else {
        return false;
    };
    host == address
        && !port.is_empty()
        && port.bytes().all(|byte| byte.is_ascii_digit())
        && port.parse::<u16>().ok() == http_port.checked_add(21)
}

pub(super) fn resolve_rtsp_peer(
    mut peer_addr: SocketAddr,
    url: Option<&str>,
    legacy_enet: bool,
) -> io::Result<(SocketAddr, bool)> {
    let Some(url) = url.filter(|s| !s.trim().is_empty()) else {
        peer_addr.set_port(48010);
        return Ok((peer_addr, false));
    };
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid RTSP URL"))?;
    let encrypted = match scheme {
        "rtspenc" if !legacy_enet => true,
        "rtsp" | "rtspru" => false,
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "Unsupported RTSP scheme")),
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let port = if let Some(v6) = authority.strip_prefix('[') {
        let (_, suffix) = v6
            .split_once(']')
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid IPv6 RTSP URL"))?;
        suffix
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(48010)
    } else {
        authority
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse::<u16>().ok())
            .unwrap_or(48010)
    };
    peer_addr.set_port(port.max(1));
    Ok((peer_addr, encrypted))
}
