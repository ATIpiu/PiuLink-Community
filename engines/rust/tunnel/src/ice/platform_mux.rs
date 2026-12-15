use super::{
    ice_debug_log, physical, probe_stun_ipv4_with_delays, resolve_ipv4_via_direct_dns,
    resolve_stun_ipv4, single_ip_net, STUN_PROBE_DELAYS_MS,
};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
    sync::Arc,
};
use tokio::sync::mpsc;
use webrtc_util::vnet::net::Net;

#[cfg(windows)]
pub(super) fn disable_udp_connreset(sock: &std::net::UdpSocket) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{WSAIoctl, SIO_UDP_CONNRESET, SOCKET};

    let enable: i32 = 0;
    let mut bytes_returned: u32 = 0;
    unsafe {
        let _ = WSAIoctl(
            sock.as_raw_socket() as SOCKET,
            SIO_UDP_CONNRESET,
            (&enable as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
            std::ptr::null_mut(),
            0,
            &mut bytes_returned,
            std::ptr::null_mut(),
            None,
        );
    }
}

#[cfg(windows)]
use crate::net_iface::windows_physical_addresses;

#[cfg(windows)]
pub(super) struct WindowsV4Mux {
    pub(super) iface_name: String,
    pub(super) net: Arc<Net>,
    pub(super) sock: tokio::net::UdpSocket,
    pub(super) bound_srflx: Option<(SocketAddr, Option<IpAddr>, u16)>,
}

#[cfg(windows)]
pub(super) struct WindowsV6Mux {
    pub(super) iface_name: String,
    pub(super) net: Arc<Net>,
    pub(super) sock: tokio::net::UdpSocket,
}

#[cfg(windows)]
pub(super) struct WindowsMuxSetup {
    pub(super) v4: Option<WindowsV4Mux>,
    pub(super) v6: Option<WindowsV6Mux>,
}

#[cfg(windows)]
fn set_windows_unicast_if_v4(sock: &std::net::UdpSocket, if_index: u32) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        setsockopt, IPPROTO_IP, IP_UNICAST_IF, SOCKET,
    };
    if if_index == 0 {
        return;
    }
    // Windows IP_UNICAST_IF expects the interface index in network byte order.
    let val = if_index.to_be();
    unsafe {
        let _ = setsockopt(
            sock.as_raw_socket() as SOCKET,
            IPPROTO_IP as i32,
            IP_UNICAST_IF as i32,
            (&val as *const u32).cast::<u8>(),
            std::mem::size_of::<u32>() as i32,
        );
    }
}

#[cfg(windows)]
fn set_windows_unicast_if_v6(sock: &socket2::Socket, if_index: u32) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        setsockopt, IPPROTO_IPV6, IPV6_UNICAST_IF, SOCKET,
    };
    if if_index == 0 {
        return;
    }
    // Windows IPV6_UNICAST_IF expects the interface index in host byte order.
    unsafe {
        let _ = setsockopt(
            sock.as_raw_socket() as SOCKET,
            IPPROTO_IPV6 as i32,
            IPV6_UNICAST_IF as i32,
            (&if_index as *const u32).cast::<u8>(),
            std::mem::size_of::<u32>() as i32,
        );
    }
}

#[cfg(windows)]
async fn resolve_stun_ipv4_windows_iface(
    host: &str,
    port: u16,
    ip: Ipv4Addr,
    if_index: u32,
) -> Option<SocketAddr> {
    let std_sock = std::net::UdpSocket::bind(SocketAddr::from((ip, 0))).ok()?;
    set_windows_unicast_if_v4(&std_sock, if_index);
    disable_udp_connreset(&std_sock);
    std_sock.set_nonblocking(true).ok()?;
    let tokio_sock = tokio::net::UdpSocket::from_std(std_sock).ok()?;
    resolve_ipv4_via_direct_dns(&tokio_sock, host, port).await
}

#[cfg(windows)]
pub(super) async fn setup_windows_physical_mux(stun_host: Option<&str>) -> Result<WindowsMuxSetup, String> {
    let addrs = windows_physical_addresses();
    let stun_server = if let Some(host) = stun_host {
        resolve_stun_ipv4(host, 3478).await
    } else {
        None
    };

    let mut chosen_v4: Option<(String, Ipv4Addr, tokio::net::UdpSocket, Option<SocketAddr>)> = None;

    if let Some(host) = stun_host {
        if !addrs.ipv4.is_empty() {
            let total = addrs.ipv4.len();
            let (tx, mut rx) = mpsc::channel(total);
            for (idx, (iface_name, ip, if_index)) in addrs.ipv4.iter().cloned().enumerate() {
                let tx = tx.clone();
                let host = host.to_owned();
                tokio::spawn(async move {
                    let server = match stun_server {
                        Some(s) => s,
                        None => match resolve_stun_ipv4_windows_iface(&host, 3478, ip, if_index).await {
                            Some(s) => s,
                            None => {
                                let _ = tx.send((idx, None)).await;
                                return;
                            }
                        },
                    };
                    let Ok(std_sock) = std::net::UdpSocket::bind(SocketAddr::from((ip, 0))) else {
                        let _ = tx.send((idx, None)).await;
                        return;
                    };
                    set_windows_unicast_if_v4(&std_sock, if_index);
                    disable_udp_connreset(&std_sock);
                    if std_sock.set_nonblocking(true).is_err() {
                        let _ = tx.send((idx, None)).await;
                        return;
                    }
                    let Ok(tokio_sock) = tokio::net::UdpSocket::from_std(std_sock) else {
                        let _ = tx.send((idx, None)).await;
                        return;
                    };
                    let srflx =
                        probe_stun_ipv4_with_delays(&tokio_sock, server, STUN_PROBE_DELAYS_MS)
                            .await;
                    let res = srflx.map(|mapped| (iface_name, ip, tokio_sock, mapped));
                    let _ = tx.send((idx, res)).await;
                });
            }
            drop(tx);

            let mut best: Option<(usize, String, Ipv4Addr, tokio::net::UdpSocket, SocketAddr)> =
                None;
            while let Some((idx, outcome)) = rx.recv().await {
                if let Some((iface_name, ip, tokio_sock, mapped)) = outcome {
                    if idx == 0 {
                        chosen_v4 = Some((iface_name, ip, tokio_sock, Some(mapped)));
                        break;
                    }
                    if best.as_ref().is_none_or(|(best_idx, ..)| idx < *best_idx) {
                        best = Some((idx, iface_name, ip, tokio_sock, mapped));
                    }
                }
            }
            if chosen_v4.is_none() {
                if let Some((_, iface_name, ip, tokio_sock, mapped)) = best {
                    chosen_v4 = Some((iface_name, ip, tokio_sock, Some(mapped)));
                }
            }
        }
    }

    if chosen_v4.is_none() {
        if let Some((iface_name, ip, if_index)) = addrs.ipv4.first().cloned() {
            if let Ok(std_sock) = std::net::UdpSocket::bind(SocketAddr::from((ip, 0))) {
                set_windows_unicast_if_v4(&std_sock, if_index);
                disable_udp_connreset(&std_sock);
                if std_sock.set_nonblocking(true).is_ok() {
                    if let Ok(tokio_sock) = tokio::net::UdpSocket::from_std(std_sock) {
                        chosen_v4 = Some((iface_name, ip, tokio_sock, None));
                    }
                }
            }
        } else if addrs.ipv6.is_empty() {
            let std_sock = std::net::UdpSocket::bind("0.0.0.0:0")
                .map_err(|e| format!("bind fallback UDP socket: {e}"))?;
            disable_udp_connreset(&std_sock);
            std_sock
                .set_nonblocking(true)
                .map_err(|e| format!("set nonblocking UDP socket: {e}"))?;
            let tokio_sock = tokio::net::UdpSocket::from_std(std_sock)
                .map_err(|e| format!("wrap tokio UDP socket: {e}"))?;
            let srflx = if let Some(server) = stun_server {
                probe_stun_ipv4_with_delays(&tokio_sock, server, STUN_PROBE_DELAYS_MS).await
            } else {
                None
            };
            let local_ip = stun_server
                .and_then(probe_default_local_ipv4)
                .or_else(|| {
                    srflx.and_then(|addr| match addr.ip() {
                        IpAddr::V4(ip) if usable(IpAddr::V4(ip)) => Some(ip),
                        _ => None,
                    })
                })
                .ok_or_else(|| "no direct UDP candidates on physical interfaces".to_string())?;
            chosen_v4 = Some(("default".to_owned(), local_ip, tokio_sock, srflx));
        }
    }

    let preferred_iface = chosen_v4.as_ref().map(|(name, ..)| name.as_str());
    let chosen_v6 = pick_and_bind_windows_v6(&addrs.ipv6, preferred_iface);

    let v4 = chosen_v4.map(|(iface_name, local_ip, sock, srflx)| {
        let local_port = sock.local_addr().map(|a| a.port()).unwrap_or(0);
        ice_debug_log(&format!(
            "[ICE_DEBUG][win-mux-v4] iface={iface_name:?} local={local_ip}:{local_port} srflx={srflx:?}"
        ));
        let net = single_ip_net(&iface_name, IpAddr::V4(local_ip));
        let bound_srflx = srflx.map(|mapped| (mapped, Some(IpAddr::V4(local_ip)), local_port));
        WindowsV4Mux {
            iface_name,
            net,
            sock,
            bound_srflx,
        }
    });

    if v4.is_none() && chosen_v6.is_none() {
        return Err("no direct UDP candidates on physical interfaces".into());
    }

    Ok(WindowsMuxSetup { v4, v6: chosen_v6 })
}

#[cfg(windows)]
fn pick_and_bind_windows_v6(
    candidates: &[(String, Ipv6Addr, u32)],
    preferred_iface: Option<&str>,
) -> Option<WindowsV6Mux> {
    let ordered: Vec<(String, Ipv6Addr, u32)> = if let Some(pref) = preferred_iface {
        let mut same = Vec::new();
        let mut rest = Vec::new();
        for item in candidates {
            if item.0 == pref {
                same.push(item.clone());
            } else {
                rest.push(item.clone());
            }
        }
        same.extend(rest);
        same
    } else {
        candidates.to_vec()
    };

    for (iface_name, ip, if_index) in ordered {
        let sock = match socket2::Socket::new(
            socket2::Domain::IPV6,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        ) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let _ = sock.set_only_v6(true);
        set_windows_unicast_if_v6(&sock, if_index);
        let bind_addr = SocketAddr::V6(SocketAddrV6::new(ip, 0, 0, 0));
        if sock.bind(&socket2::SockAddr::from(bind_addr)).is_err() {
            continue;
        }
        if sock.set_nonblocking(true).is_err() {
            continue;
        }
        let std_sock: std::net::UdpSocket = sock.into();
        disable_udp_connreset(&std_sock);
        if let Ok(tokio_sock) = tokio::net::UdpSocket::from_std(std_sock) {
            let local_port = tokio_sock.local_addr().map(|a| a.port()).unwrap_or(0);
            ice_debug_log(&format!(
                "[ICE_DEBUG][win-mux-v6] iface={iface_name:?} local=[{ip}]:{local_port}"
            ));
            let net = single_ip_net(&iface_name, IpAddr::V6(ip));
            return Some(WindowsV6Mux {
                iface_name,
                net,
                sock: tokio_sock,
            });
        }
    }
    None
}

#[cfg(windows)]
pub(super) fn probe_default_local_ipv4(target: SocketAddr) -> Option<Ipv4Addr> {
    let sock = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect(target).ok()?;
    match sock.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if usable(IpAddr::V4(ip)) => Some(ip),
        _ => None,
    }
}

fn is_global_ipv6(ip: Ipv6Addr) -> bool {
    crate::net_iface::is_global_ipv6(ip)
}

pub(super) fn usable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            (1..224).contains(&a)
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !(a == 198 && matches!(b, 18 | 19))
        }
        IpAddr::V6(ip) => is_global_ipv6(ip) || ip.is_unique_local(),
    }
}

pub(super) fn first_physical_ipv4() -> Option<Ipv4Addr> {
    let Net::Ifs(ifs) = Net::new(None) else {
        return None;
    };
    for entry in ifs {
        if !physical(entry.name()) {
            continue;
        }
        for net_addr in entry.addrs() {
            if let IpAddr::V4(ip) = net_addr.addr() {
                if usable(IpAddr::V4(ip)) {
                    return Some(ip);
                }
            }
        }
    }
    None
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(super) struct AppleV4Mux {
    pub(super) iface_name: String,
    pub(super) net: Arc<Net>,
    pub(super) sock: tokio::net::UdpSocket,
    pub(super) bound_srflx: Option<(SocketAddr, Option<IpAddr>, u16)>,
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(super) struct AppleV6Mux {
    pub(super) iface_name: String,
    pub(super) net: Arc<Net>,
    pub(super) sock: tokio::net::UdpSocket,
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(super) struct AppleMuxSetup {
    pub(super) v4: Option<AppleV4Mux>,
    pub(super) v6: Option<AppleV6Mux>,
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn set_apple_bound_if_v4(fd: i32, if_index: u32) {
    if if_index == 0 {
        return;
    }
    // macOS / iOS IP_BOUND_IF = 25 on IPPROTO_IP
    const IP_BOUND_IF: libc::c_int = 25;
    unsafe {
        let _ = libc::setsockopt(
            fd,
            libc::IPPROTO_IP,
            IP_BOUND_IF,
            (&if_index as *const u32).cast::<libc::c_void>(),
            std::mem::size_of::<u32>() as libc::socklen_t,
        );
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn set_apple_bound_if_v6(fd: i32, if_index: u32) {
    if if_index == 0 {
        return;
    }
    // macOS / iOS IPV6_BOUND_IF = 125 on IPPROTO_IPV6
    const IPV6_BOUND_IF: libc::c_int = 125;
    unsafe {
        let _ = libc::setsockopt(
            fd,
            libc::IPPROTO_IPV6,
            IPV6_BOUND_IF,
            (&if_index as *const u32).cast::<libc::c_void>(),
            std::mem::size_of::<u32>() as libc::socklen_t,
        );
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
async fn resolve_stun_ipv4_apple_iface(
    host: &str,
    port: u16,
    ip: Ipv4Addr,
    if_index: u32,
) -> Option<SocketAddr> {
    use std::os::fd::AsRawFd;
    let std_sock = std::net::UdpSocket::bind(SocketAddr::from((ip, 0))).ok()?;
    set_apple_bound_if_v4(std_sock.as_raw_fd(), if_index);
    std_sock.set_nonblocking(true).ok()?;
    let tokio_sock = tokio::net::UdpSocket::from_std(std_sock).ok()?;
    resolve_ipv4_via_direct_dns(&tokio_sock, host, port).await
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(super) async fn setup_apple_physical_mux(stun_host: Option<&str>) -> Result<AppleMuxSetup, String> {
    use std::os::fd::AsRawFd;
    let phys = crate::net_iface::enumerate_physical_interfaces();
    let v4_candidates: Vec<(String, Ipv4Addr, u32)> = phys
        .ipv4
        .into_iter()
        .filter(|i| i.if_index != 0)
        .map(|i| (i.name, i.ip, i.if_index))
        .collect();
    let v6_candidates: Vec<(String, Ipv6Addr, u32)> = phys
        .ipv6
        .into_iter()
        .filter(|i| i.if_index != 0)
        .map(|i| (i.name, i.ip, i.if_index))
        .collect();

    let stun_server = if let Some(host) = stun_host {
        resolve_stun_ipv4(host, 3478).await
    } else {
        None
    };

    let mut chosen_v4: Option<(String, Ipv4Addr, tokio::net::UdpSocket, Option<SocketAddr>)> = None;
    if let Some(host) = stun_host {
        if !v4_candidates.is_empty() {
            let (tx, mut rx) = mpsc::channel(v4_candidates.len());
            for (idx, (iface_name, ip, if_index)) in v4_candidates.iter().cloned().enumerate() {
                let tx = tx.clone();
                let host = host.to_owned();
                tokio::spawn(async move {
                    let server = match stun_server {
                        Some(s) => s,
                        None => match resolve_stun_ipv4_apple_iface(&host, 3478, ip, if_index).await {
                            Some(s) => s,
                            None => {
                                let _ = tx.send((idx, None)).await;
                                return;
                            }
                        },
                    };
                    let Ok(std_sock) = std::net::UdpSocket::bind(SocketAddr::from((ip, 0))) else {
                        let _ = tx.send((idx, None)).await;
                        return;
                    };
                    set_apple_bound_if_v4(std_sock.as_raw_fd(), if_index);
                    if std_sock.set_nonblocking(true).is_err() {
                        let _ = tx.send((idx, None)).await;
                        return;
                    }
                    let Ok(tokio_sock) = tokio::net::UdpSocket::from_std(std_sock) else {
                        let _ = tx.send((idx, None)).await;
                        return;
                    };
                    let srflx =
                        probe_stun_ipv4_with_delays(&tokio_sock, server, STUN_PROBE_DELAYS_MS).await;
                    let res = srflx.map(|mapped| (iface_name, ip, tokio_sock, mapped));
                    let _ = tx.send((idx, res)).await;
                });
            }
            drop(tx);
            let mut best: Option<(usize, String, Ipv4Addr, tokio::net::UdpSocket, SocketAddr)> = None;
            while let Some((idx, outcome)) = rx.recv().await {
                if let Some((iface_name, ip, tokio_sock, mapped)) = outcome {
                    if idx == 0 {
                        chosen_v4 = Some((iface_name, ip, tokio_sock, Some(mapped)));
                        break;
                    }
                    if best.as_ref().is_none_or(|(best_idx, ..)| idx < *best_idx) {
                        best = Some((idx, iface_name, ip, tokio_sock, mapped));
                    }
                }
            }
            if chosen_v4.is_none() {
                if let Some((_, iface_name, ip, tokio_sock, mapped)) = best {
                    chosen_v4 = Some((iface_name, ip, tokio_sock, Some(mapped)));
                }
            }
        }
    }
    if chosen_v4.is_none() {
        if let Some((iface_name, ip, if_index)) = v4_candidates.first().cloned() {
            if let Ok(std_sock) = std::net::UdpSocket::bind(SocketAddr::from((ip, 0))) {
                set_apple_bound_if_v4(std_sock.as_raw_fd(), if_index);
                if std_sock.set_nonblocking(true).is_ok() {
                    if let Ok(tokio_sock) = tokio::net::UdpSocket::from_std(std_sock) {
                        chosen_v4 = Some((iface_name, ip, tokio_sock, None));
                    }
                }
            }
        }
    }

    let preferred_iface = chosen_v4.as_ref().map(|(name, ..)| name.as_str());
    let mut ordered_v6 = Vec::new();
    if let Some(pref) = preferred_iface {
        for item in &v6_candidates {
            if item.0 == pref {
                ordered_v6.push(item.clone());
            }
        }
        for item in &v6_candidates {
            if item.0 != pref {
                ordered_v6.push(item.clone());
            }
        }
    } else {
        ordered_v6 = v6_candidates;
    }
    let mut chosen_v6 = None;
    for (iface_name, ip, if_index) in ordered_v6 {
        let Ok(sock) = socket2::Socket::new(
            socket2::Domain::IPV6,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        ) else {
            continue;
        };
        let _ = sock.set_only_v6(true);
        set_apple_bound_if_v6(sock.as_raw_fd(), if_index);
        let bind_addr = SocketAddr::V6(SocketAddrV6::new(ip, 0, 0, 0));
        if sock.bind(&socket2::SockAddr::from(bind_addr)).is_err() || sock.set_nonblocking(true).is_err() {
            continue;
        }
        let std_sock: std::net::UdpSocket = sock.into();
        if let Ok(tokio_sock) = tokio::net::UdpSocket::from_std(std_sock) {
            let local_port = tokio_sock.local_addr().map(|a| a.port()).unwrap_or(0);
            ice_debug_log(&format!(
                "[ICE_DEBUG][apple-mux-v6] iface={iface_name:?} local=[{ip}]:{local_port}"
            ));
            chosen_v6 = Some(AppleV6Mux {
                net: single_ip_net(&iface_name, IpAddr::V6(ip)),
                iface_name,
                sock: tokio_sock,
            });
            break;
        }
    }

    let v4 = chosen_v4.map(|(iface_name, local_ip, sock, srflx)| {
        let local_port = sock.local_addr().map(|a| a.port()).unwrap_or(0);
        ice_debug_log(&format!(
            "[ICE_DEBUG][apple-mux-v4] iface={iface_name:?} local={local_ip}:{local_port} srflx={srflx:?}"
        ));
        let net = single_ip_net(&iface_name, IpAddr::V4(local_ip));
        let bound_srflx = srflx.map(|mapped| (mapped, Some(IpAddr::V4(local_ip)), local_port));
        AppleV4Mux {
            iface_name,
            net,
            sock,
            bound_srflx,
        }
    });

    if v4.is_none() && chosen_v6.is_none() {
        return Err("no direct UDP candidates on Apple physical interfaces".into());
    }
    Ok(AppleMuxSetup { v4, v6: chosen_v6 })
}
