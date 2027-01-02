use rand::RngCore;
use std::{
    collections::HashSet,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::Duration,
};
use webrtc_util::vnet::net::Net;

#[derive(Clone, Debug)]
pub struct V4IfaceAddr {
    pub name: String,
    pub ip: Ipv4Addr,
    pub if_index: u32,
    pub netmask: Option<Ipv4Addr>,
}

#[derive(Clone, Debug)]
pub struct V6IfaceAddr {
    pub name: String,
    pub ip: Ipv6Addr,
    pub if_index: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PhysicalInterfaces {
    pub ipv4: Vec<V4IfaceAddr>,
    pub ipv6: Vec<V6IfaceAddr>,
}

pub(crate) fn is_global_ipv6(ip: Ipv6Addr) -> bool {
    let segs = ip.segments();
    // 2000::/3 global unicast, excluding RFC 5180 benchmarking/Fake-IP 2001:2::/48,
    // Teredo 2001:0::/32, and 6to4 2002::/16 transition tunnels.
    (segs[0] >> 13) == 1
        && !(segs[0] == 0x2001 && segs[1] == 0x0002 && segs[2] == 0x0000)
        && !(segs[0] == 0x2001 && segs[1] == 0x0000)
        && segs[0] != 0x2002
}

pub(crate) fn usable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, _, _] = ip.octets();
            (1..224).contains(&a)
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !(a == 198 && matches!(b, 18 | 19))
        }
        // Exclude fc00::/7 ULA (including Mihomo IPv6 Fake-IP ranges) from WAN
        // interface / STUN / Srflx paths; LAN ULA hints use `usable_lan` or explicit checks.
        IpAddr::V6(ip) => is_global_ipv6(ip),
    }
}

#[allow(dead_code)]
pub(crate) fn usable_lan(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(_) => usable(ip),
        IpAddr::V6(ip) => is_global_ipv6(ip) || ip.is_unique_local(),
    }
}

pub(crate) fn physical(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if name == "lo" || name == "lo0" || name.starts_with("loopback") {
        return false;
    }
    if name.contains("vpn")
        || name.contains("sstap")
        || name.contains("bluetooth")
        || name.contains("蓝牙")
        || name.contains("clash")
        || name.contains("mihomo")
        || name.contains("sing-box")
        || name.contains("singbox")
        || name.contains("wintun")
        || name.contains("wireguard")
        || name.contains("zerotier")
        || name.contains("tailscale")
        || name.contains("oray")
        || name.contains("pgy")
        || name.contains("lets")
        || name.contains("sunlogin")
        || name.contains("todesk")
        || name.contains("gameviewer")
        || name.contains("parsec")
        || name.contains("leigod")
        || name.contains("qiyou")
        || name.contains("biubiu")
        || name.contains("netbird")
        || name.contains("warp")
        || name.starts_with("local area connection*")
        || name.starts_with("本地连接*")
    {
        return false;
    }
    ![
            "tailscale",
            "radmin",
            "hamachi",
            "nordlynx",
            "mullvad",
            "easytier",
            "oray",
            "pgy",
            "sangfor",
            "sstap",
            "netch",
            "nekoray",
            "tun2socks",
            "v2ray",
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
            "sstap",
            "vethernet",
            "vmenet",
            "feth",
            "zt",
            "cni",
            "flannel",
            "cilium",
            "podman",
            "lxc",
            "incus",
            "cali",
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
            "r_rmnet",
            "epdg",
            "swlan",
            "p2p",
            "ap0",
            "ap1",
            "ims",
            "v4-epdg",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

#[allow(dead_code)]
pub(crate) fn is_ppp_interface(name: &str) -> bool {
    name.trim().to_ascii_lowercase().starts_with("ppp")
}

#[allow(dead_code)]
pub(crate) fn is_global_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            let is_cgnat = a == 100 && (64..=127).contains(&b);
            let is_benchmark = a == 198 && matches!(b, 18 | 19);
            !v4.is_private()
                && !v4.is_loopback()
                && !v4.is_unspecified()
                && !v4.is_link_local()
                && !v4.is_multicast()
                && !v4.is_broadcast()
                && a < 240
                && !is_cgnat
                && !is_benchmark
        }
        IpAddr::V6(v6) => is_global_ipv6(v6),
    }
}

/// Returns true if `name` is a physical interface, or a `ppp*` interface (e.g. Linux PPPoE)
/// holding a globally routable public IP address.
#[allow(dead_code)]
pub(crate) fn physical_for_addr(name: &str, ip: IpAddr) -> bool {
    physical(name) || (is_ppp_interface(name) && is_global_public_ip(ip))
}

#[allow(dead_code)]
#[cfg(any(target_os = "macos", target_os = "ios", test))]
pub(crate) fn apple_iface_sort_key(name: &str, is_macos: bool) -> (u8, u32, String) {
    let lower = name.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("en") {
        let num = rest.parse::<u32>().unwrap_or(u32::MAX);
        if is_macos {
            // On macOS, en0 is typically built-in Wi-Fi while en1+/en5/en6 are wired
            // Ethernet / Thunderbolt / USB-C NICs. Prefer wired adapters ahead of en0.
            let rank = if num == 0 { 1 } else { 0 };
            return (rank, num, lower);
        }
        return (0, num, lower);
    }
    if lower.starts_with("pdp_ip") {
        let num = lower
            .strip_prefix("pdp_ip")
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(u32::MAX);
        return (if is_macos { 3 } else { 2 }, num, lower);
    }
    (if is_macos { 2 } else { 1 }, 0, lower)
}

#[cfg(any(windows, test))]
fn windows_description_is_vpn_or_local_virtual(desc: &str) -> bool {
    let desc = desc.to_ascii_lowercase();
    [
        "wintun",
        "tap-windows",
        "tap-win",
        "openvpn",
        "wireguard",
        "zerotier",
        "tailscale",
        "radmin",
        "hamachi",
        "wi-fi direct",
        "bluetooth",
        "npcap",
        "loopback",
        "vpn",
        "sangfor",
        "oray",
        "easytier",
        "anyconnect",
        "fortinet",
        "tunnel",
        "sstap",
        "netch",
        "nekoray",
        "tun2socks",
        "v2ray",
        "mihomo",
        "clash",
        "sing-box",
        "singbox",
        "pgy",
        "lets",
        "sunlogin",
        "todesk",
        "gameviewer",
        "parsec",
        "leigod",
        "qiyou",
        "biubiu",
        "netbird",
        "warp",
    ]
    .iter()
    .any(|kw| desc.contains(kw))
}

#[cfg(any(windows, test))]
fn windows_description_is_vm_virtual(desc: &str) -> bool {
    let desc = desc.to_ascii_lowercase();
    ["virtual", "hyper-v", "vmware", "virtualbox", "virtio"]
        .iter()
        .any(|kw| desc.contains(kw))
}

#[cfg(any(windows, test))]
fn windows_description_is_virtual(desc: &str) -> bool {
    windows_description_is_vpn_or_local_virtual(desc) || windows_description_is_vm_virtual(desc)
}

pub(crate) const UDP_RECV_NETWORK_DOWN_BACKOFF: Duration = Duration::from_millis(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UdpRecvErrorClass {
    Transient,
    NetworkDown,
    Fatal,
}

pub(crate) fn is_network_down_udp_error(err: &io::Error) -> bool {
    if matches!(
        err.kind(),
        io::ErrorKind::NetworkDown
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::AddrNotAvailable
    ) {
        return true;
    }
    #[cfg(unix)]
    if matches!(
        err.raw_os_error(),
        Some(
            libc::ENETDOWN
                | libc::ENETUNREACH
                | libc::EHOSTDOWN
                | libc::EHOSTUNREACH
                | libc::EADDRNOTAVAIL
        )
    ) {
        return true;
    }
    #[cfg(windows)]
    if matches!(
        err.raw_os_error(),
        Some(10049 | 10050 | 10051 | 10052 | 10065)
    ) {
        return true;
    }
    false
}

pub(crate) fn classify_udp_recv_error(err: &io::Error) -> UdpRecvErrorClass {
    if is_network_down_udp_error(err) {
        return UdpRecvErrorClass::NetworkDown;
    }
    if matches!(
        err.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::Interrupted
            | io::ErrorKind::WouldBlock
    ) {
        return UdpRecvErrorClass::Transient;
    }
    #[cfg(unix)]
    if matches!(err.raw_os_error(), Some(libc::ENOBUFS | libc::EMSGSIZE)) {
        return UdpRecvErrorClass::Transient;
    }
    #[cfg(windows)]
    if matches!(
        err.raw_os_error(),
        Some(996 | 997 | 10035 | 10036 | 10037 | 10040 | 10054 | 10055 | 10061)
    ) {
        return UdpRecvErrorClass::Transient;
    }
    UdpRecvErrorClass::Fatal
}

pub(crate) fn is_transient_udp_recv_error(err: &io::Error) -> bool {
    !matches!(classify_udp_recv_error(err), UdpRecvErrorClass::Fatal)
}

pub(crate) fn is_network_down_udp_send_error(err: &io::Error) -> bool {
    #[cfg(unix)]
    if matches!(
        err.raw_os_error(),
        Some(libc::ENETUNREACH | libc::EHOSTUNREACH | libc::ENETDOWN | libc::EHOSTDOWN)
    ) {
        return true;
    }
    #[cfg(windows)]
    if matches!(err.raw_os_error(), Some(10050 | 10051 | 10065)) {
        return true;
    }
    false
}

pub(crate) fn is_transient_udp_send_error(err: &io::Error) -> bool {
    if matches!(
        err.kind(),
        io::ErrorKind::WouldBlock
            | io::ErrorKind::Interrupted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
    ) {
        return true;
    }
    #[cfg(unix)]
    if matches!(
        err.raw_os_error(),
        Some(
            libc::ENOBUFS
                | libc::ENETUNREACH
                | libc::EHOSTUNREACH
                | libc::ENETDOWN
                | libc::EHOSTDOWN
                | libc::EMSGSIZE
                | libc::EADDRNOTAVAIL
        )
    ) {
        return true;
    }
    #[cfg(windows)]
    if matches!(
        err.raw_os_error(),
        Some(996 | 997 | 10035 | 10036 | 10037 | 10055 | 10054 | 10040 | 10051 | 10065 | 10049)
    ) {
        return true;
    }
    false
}

#[cfg(windows)]
pub(crate) fn disable_udp_connreset(sock: &std::net::UdpSocket) {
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

#[cfg(not(windows))]
#[allow(dead_code)]
pub(crate) fn disable_udp_connreset(_sock: &std::net::UdpSocket) {}

#[cfg(windows)]
pub(crate) fn set_windows_unicast_if_v4(sock: &std::net::UdpSocket, if_index: u32) {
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
pub(crate) fn set_windows_unicast_if_v6(sock: &socket2::Socket, if_index: u32) {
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

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn set_apple_bound_if_v4(fd: i32, if_index: u32) {
    if if_index == 0 {
        return;
    }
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
pub(crate) fn set_apple_bound_if_v6(fd: i32, if_index: u32) {
    if if_index == 0 {
        return;
    }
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
pub(crate) fn apple_if_index(name: &str) -> u32 {
    let Ok(cstr) = std::ffi::CString::new(name) else {
        return 0;
    };
    unsafe { libc::if_nametoindex(cstr.as_ptr()) }
}

#[cfg(target_os = "linux")]
pub(crate) fn set_linux_bound_if(fd: libc::c_int, if_index: u32) {
    if if_index == 0 {
        return;
    }
    // Linux >= 5.7 allows unprivileged SO_BINDTODEVICE (applies to both IPv4 and IPv6
    // unicast egress routing, bypassing TUN/policy tables). Best-effort so older kernels
    // returning EPERM gracefully fall back to local-IP binding.
    let mut name_buf = [0 as libc::c_char; libc::IF_NAMESIZE];
    let name_ptr = unsafe { libc::if_indextoname(if_index, name_buf.as_mut_ptr()) };
    if name_ptr.is_null() {
        return;
    }
    let name_len = unsafe { libc::strlen(name_ptr) };
    if name_len == 0 || name_len >= libc::IF_NAMESIZE {
        return;
    }
    unsafe {
        let rc = libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_BINDTODEVICE,
            name_ptr.cast::<libc::c_void>(),
            (name_len + 1) as libc::socklen_t,
        );
        if rc != 0 {
            let err = std::io::Error::last_os_error();
            eprintln!(
                "[piulink-tunnel] SO_BINDTODEVICE(if_index={if_index}) failed: {err} (falling back to routing table)"
            );
        }
    }
}

#[cfg(windows)]
pub(crate) struct WindowsPhysicalAddresses {
    pub ipv4: Vec<(String, Ipv4Addr, u32)>,
    pub ipv6: Vec<(String, Ipv6Addr, u32)>,
}

#[cfg(windows)]
unsafe fn decode_wide_cstr(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
}

#[cfg(windows)]
type Adapter = windows_sys::Win32::NetworkManagement::IpHelper::IP_ADAPTER_ADDRESSES_LH;

#[cfg(windows)]
fn query_adapter_buffer(mut query: impl FnMut(*mut Adapter, &mut u32) -> u32) -> Option<Vec<u64>> {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    const { assert!(std::mem::align_of::<Adapter>() <= std::mem::align_of::<u64>()); }
    let mut size = 32 * 1024u32;
    for _ in 0..4 {
        let capacity = size;
        let mut storage = vec![0u64; (capacity as usize).div_ceil(std::mem::size_of::<u64>())];
        match query(storage.as_mut_ptr().cast(), &mut size) {
            NO_ERROR => return Some(storage),
            ERROR_BUFFER_OVERFLOW if size > capacity => continue,
            _ => return None,
        }
    }
    None
}

#[cfg(windows)]
fn adapter_buffer(family: u32, flags: u32) -> Option<Vec<u64>> {
    use windows_sys::Win32::NetworkManagement::IpHelper::GetAdaptersAddresses;
    query_adapter_buffer(|head, size| unsafe {
        GetAdaptersAddresses(family, flags, std::ptr::null_mut(), head, size)
    })
}

#[cfg(windows)]
fn windows_physical_interfaces_inner() -> PhysicalInterfaces {
    use windows_sys::Win32::{
        NetworkManagement::{
            IpHelper::{
                GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
                GAA_FLAG_SKIP_MULTICAST, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL,
                IP_ADAPTER_ADDRESSES_LH,
            },
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{
            IpDadStatePreferred, AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6,
        },
    };

    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let Some(buf) = adapter_buffer(AF_UNSPEC as u32, flags) else {
        return PhysicalInterfaces::default();
    };

    let mut primary_v4: Vec<(u32, V4IfaceAddr)> = Vec::new();
    let mut vm_fallback_v4: Vec<(u32, V4IfaceAddr)> = Vec::new();
    let mut secondary_v4: Vec<(u32, V4IfaceAddr)> = Vec::new();
    let mut seen_v4 = HashSet::new();

    let mut primary_v6: Vec<(u32, V6IfaceAddr)> = Vec::new();
    let mut vm_fallback_v6: Vec<(u32, V6IfaceAddr)> = Vec::new();
    let mut secondary_v6: Vec<(u32, V6IfaceAddr)> = Vec::new();
    let mut seen_v6 = HashSet::new();

    let mut adapter = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();

    while !adapter.is_null() {
        let entry = unsafe { &*adapter };
        if entry.OperStatus == IfOperStatusUp
            && entry.IfType != IF_TYPE_SOFTWARE_LOOPBACK
            && entry.IfType != IF_TYPE_TUNNEL
        {
            let name = unsafe { decode_wide_cstr(entry.FriendlyName) };
            let desc = unsafe { decode_wide_cstr(entry.Description) };
            let has_gateway = !entry.FirstGatewayAddress.is_null();
            let is_vm_gateway = has_gateway
                && !windows_description_is_vpn_or_local_virtual(&desc)
                && windows_description_is_vm_virtual(&desc);
            if !name.is_empty()
                && physical(&name)
                && (!windows_description_is_virtual(&desc) || is_vm_gateway)
            {
                let is_secondary = !has_gateway;
                let v4_metric = entry.Ipv4Metric;
                let v6_metric = entry.Ipv6Metric;
                let v4_if_index = unsafe { entry.Anonymous1.Anonymous.IfIndex };
                let v6_if_index = entry.Ipv6IfIndex;
                let mut unicast = entry.FirstUnicastAddress;
                while !unicast.is_null() {
                    let u = unsafe { &*unicast };
                    let sa = u.Address.lpSockaddr;
                    if !sa.is_null() && u.DadState == IpDadStatePreferred {
                        let family = unsafe { (*sa).sa_family };
                        if family == AF_INET
                            && (u.Address.iSockaddrLength as usize)
                                >= std::mem::size_of::<SOCKADDR_IN>()
                        {
                            let sin = unsafe { &*(sa.cast::<SOCKADDR_IN>()) };
                            let ip =
                                Ipv4Addr::from(unsafe { sin.sin_addr.S_un.S_addr }.to_ne_bytes());
                            if usable(IpAddr::V4(ip)) && seen_v4.insert((name.clone(), ip)) {
                                let netmask = (1..=32).contains(&u.OnLinkPrefixLength).then(|| {
                                    Ipv4Addr::from(
                                        u32::MAX
                                            .checked_shl(32 - u32::from(u.OnLinkPrefixLength))
                                            .unwrap_or(0),
                                    )
                                });
                                let item = V4IfaceAddr {
                                    name: name.clone(),
                                    ip,
                                    if_index: v4_if_index,
                                    netmask,
                                };
                                if is_vm_gateway {
                                    vm_fallback_v4.push((v4_metric, item));
                                } else if is_secondary {
                                    secondary_v4.push((v4_metric, item));
                                } else {
                                    primary_v4.push((v4_metric, item));
                                }
                            }
                        } else if family == AF_INET6
                            && (u.Address.iSockaddrLength as usize)
                                >= std::mem::size_of::<SOCKADDR_IN6>()
                        {
                            let sin6 = unsafe { &*(sa.cast::<SOCKADDR_IN6>()) };
                            let ip = Ipv6Addr::from(unsafe { sin6.sin6_addr.u.Byte });
                            if usable(IpAddr::V6(ip)) && seen_v6.insert((name.clone(), ip)) {
                                let item = V6IfaceAddr {
                                    name: name.clone(),
                                    ip,
                                    if_index: v6_if_index,
                                };
                                if is_vm_gateway {
                                    vm_fallback_v6.push((v6_metric, item));
                                } else if is_secondary {
                                    secondary_v6.push((v6_metric, item));
                                } else {
                                    primary_v6.push((v6_metric, item));
                                }
                            }
                        }
                    }
                    unicast = u.Next;
                }
            }
        }
        adapter = entry.Next;
    }

    // On Cloud PCs / VMs (VirtIO, VMware, Hyper-V, VirtualBox) where no bare-metal gateway
    // NIC exists, promote default-gateway VM adapters ahead of secondary adapters.
    if primary_v4.is_empty() && !vm_fallback_v4.is_empty() {
        primary_v4 = vm_fallback_v4;
    }
    if primary_v6.is_empty() && !vm_fallback_v6.is_empty() {
        primary_v6 = vm_fallback_v6;
    }

    primary_v4.sort_by_key(|(metric, _)| *metric);
    secondary_v4.sort_by_key(|(metric, _)| *metric);
    primary_v4.extend(secondary_v4);
    primary_v6.sort_by_key(|(metric, item)| (u8::from(!is_global_ipv6(item.ip)), *metric));
    secondary_v6.sort_by_key(|(metric, item)| (u8::from(!is_global_ipv6(item.ip)), *metric));
    primary_v6.extend(secondary_v6);

    PhysicalInterfaces {
        ipv4: primary_v4.into_iter().map(|(_, item)| item).collect(),
        ipv6: primary_v6.into_iter().map(|(_, item)| item).collect(),
    }
}

#[cfg(windows)]
pub(crate) fn windows_physical_addresses() -> WindowsPhysicalAddresses {
    let phys = windows_physical_interfaces_inner();
    WindowsPhysicalAddresses {
        ipv4: phys
            .ipv4
            .into_iter()
            .map(|i| (i.name, i.ip, i.if_index))
            .collect(),
        ipv6: phys
            .ipv6
            .into_iter()
            .map(|i| (i.name, i.ip, i.if_index))
            .collect(),
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn apple_ipv6_addr_flags(ioctl_fd: i32, ifname: &str, sin6: &libc::sockaddr_in6) -> Option<u32> {
    if ioctl_fd < 0 || ifname.is_empty() || ifname.len() >= libc::IFNAMSIZ {
        return None;
    }
    // Verified against Darwin <netinet6/in6_var.h>:
    // SIOCGIFAFLAG_IN6 = _IOWR('i', 73, struct in6_ifreq) = 0xc1206949,
    // sizeof(struct in6_ifreq) = 288, ifr_name @ 0..16, ifru_addr / ifru_flags6 @ 16.
    const SIOCGIFAFLAG_IN6: libc::c_ulong = 0xc120_6949;
    #[repr(C)]
    union In6Ifru {
        addr: libc::sockaddr_in6,
        flags6: i32,
        _pad: [u8; 272],
    }
    #[repr(C)]
    struct In6Ifreq {
        ifr_name: [u8; 16],
        ifr_ifru: In6Ifru,
    }
    const { assert!(std::mem::size_of::<In6Ifreq>() == 288); }

    let mut req = In6Ifreq {
        ifr_name: [0u8; 16],
        ifr_ifru: In6Ifru { _pad: [0u8; 272] },
    };
    req.ifr_name[..ifname.len()].copy_from_slice(ifname.as_bytes());
    req.ifr_ifru.addr = *sin6;
    let rc = unsafe { libc::ioctl(ioctl_fd, SIOCGIFAFLAG_IN6, &mut req) };
    if rc == 0 {
        Some(unsafe { req.ifr_ifru.flags6 } as u32)
    } else {
        None
    }
}

pub(crate) fn enumerate_physical_interfaces() -> PhysicalInterfaces {
    #[cfg(windows)]
    {
        windows_physical_interfaces_inner()
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        // Darwin <netinet6/in6_var.h> IN6_IFF_* bitmask values.
        const IN6_IFF_ANYCAST: u32 = 0x0001;
        const IN6_IFF_TENTATIVE: u32 = 0x0002;
        const IN6_IFF_DUPLICATED: u32 = 0x0004;
        const IN6_IFF_DETACHED: u32 = 0x0008;
        const IN6_IFF_DEPRECATED: u32 = 0x0010;
        const IN6_IFF_UNUSABLE: u32 =
            IN6_IFF_ANYCAST | IN6_IFF_TENTATIVE | IN6_IFF_DUPLICATED | IN6_IFF_DETACHED;

        let mut out = PhysicalInterfaces::default();
        let mut ifaddrs: *mut libc::ifaddrs = std::ptr::null_mut();
        if unsafe { libc::getifaddrs(&mut ifaddrs) } != 0 || ifaddrs.is_null() {
            return out;
        }
        let ioctl_fd = unsafe { libc::socket(libc::AF_INET6, libc::SOCK_DGRAM, 0) };

        let mut seen_v4 = HashSet::new();
        let mut seen_v6 = HashSet::new();
        let mut v6_with_dep: Vec<(bool, V6IfaceAddr)> = Vec::new();
        let up_running = (libc::IFF_UP | libc::IFF_RUNNING) as u32;
        let loopback = libc::IFF_LOOPBACK as u32;

        let mut cur = ifaddrs;
        while !cur.is_null() {
            let ifa = unsafe { &*cur };
            cur = ifa.ifa_next;
            if ifa.ifa_name.is_null() || ifa.ifa_addr.is_null() {
                continue;
            }
            if (ifa.ifa_flags & up_running) != up_running || (ifa.ifa_flags & loopback) != 0 {
                continue;
            }
            let Ok(name) = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }.to_str() else {
                continue;
            };
            if !physical(name) && !is_ppp_interface(name) {
                continue;
            }
            let if_index = apple_if_index(name);
            if if_index == 0 {
                continue;
            }
            let family = unsafe { (*ifa.ifa_addr).sa_family as i32 };
            if family == libc::AF_INET {
                let sin = unsafe { &*(ifa.ifa_addr.cast::<libc::sockaddr_in>()) };
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                let netmask = if !ifa.ifa_netmask.is_null() {
                    let raw = ifa.ifa_netmask.cast::<u8>();
                    let sa_len = unsafe { *raw } as usize;
                    let sa_family = unsafe { (*ifa.ifa_netmask).sa_family as i32 };
                    if sa_len > 4 && (sa_family == libc::AF_INET || sa_family == libc::AF_UNSPEC) {
                        let mut octets = [0u8; 4];
                        let copy_len = (sa_len - 4).min(4);
                        unsafe {
                            std::ptr::copy_nonoverlapping(raw.add(4), octets.as_mut_ptr(), copy_len);
                        }
                        let mask = Ipv4Addr::from(octets);
                        (!mask.is_unspecified()).then_some(mask)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if usable(IpAddr::V4(ip))
                    && physical_for_addr(name, IpAddr::V4(ip))
                    && seen_v4.insert((name.to_owned(), ip))
                {
                    out.ipv4.push(V4IfaceAddr {
                        name: name.to_owned(),
                        ip,
                        if_index,
                        netmask,
                    });
                }
            } else if family == libc::AF_INET6 {
                let sin6 = unsafe { &*(ifa.ifa_addr.cast::<libc::sockaddr_in6>()) };
                let ip = Ipv6Addr::from(sin6.sin6_addr.s6_addr);
                if !usable(IpAddr::V6(ip)) || !physical_for_addr(name, IpAddr::V6(ip)) {
                    continue;
                }
                let mut deprecated = false;
                if let Some(flags6) = apple_ipv6_addr_flags(ioctl_fd, name, sin6) {
                    if (flags6 & IN6_IFF_UNUSABLE) != 0 {
                        continue;
                    }
                    deprecated = (flags6 & IN6_IFF_DEPRECATED) != 0;
                }
                if seen_v6.insert((name.to_owned(), ip)) {
                    v6_with_dep.push((
                        deprecated,
                        V6IfaceAddr {
                            name: name.to_owned(),
                            ip,
                            if_index,
                        },
                    ));
                }
            }
        }

        if ioctl_fd >= 0 {
            unsafe { libc::close(ioctl_fd) };
        }
        unsafe { libc::freeifaddrs(ifaddrs) };

        let is_macos = cfg!(target_os = "macos");
        out.ipv4.sort_by(|a, b| {
            (apple_iface_sort_key(&a.name, is_macos), a.ip)
                .cmp(&(apple_iface_sort_key(&b.name, is_macos), b.ip))
        });
        v6_with_dep.sort_by(|(da, a), (db, b)| {
            (
                u8::from(!is_global_ipv6(a.ip)),
                u8::from(*da),
                apple_iface_sort_key(&a.name, is_macos),
                a.ip,
            )
                .cmp(&(
                    u8::from(!is_global_ipv6(b.ip)),
                    u8::from(*db),
                    apple_iface_sort_key(&b.name, is_macos),
                    b.ip,
                ))
        });
        out.ipv6 = v6_with_dep.into_iter().map(|(_, item)| item).collect();
        out
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
    {
        let mut out = PhysicalInterfaces::default();
        let Net::Ifs(ifs) = Net::new(None) else {
            return out;
        };
        let mut seen_v4 = HashSet::new();
        let mut seen_v6 = HashSet::new();
        for entry in ifs {
            let name = entry.name().to_owned();
            if !physical(&name) && !is_ppp_interface(&name) {
                continue;
            }
            #[cfg(unix)]
            let if_index = std::ffi::CString::new(name.as_str())
                .ok()
                .map(|cstr| unsafe { libc::if_nametoindex(cstr.as_ptr()) })
                .unwrap_or(0);
            #[cfg(not(unix))]
            let if_index = 0u32;
            for net_addr in entry.addrs() {
                match net_addr.addr() {
                    IpAddr::V4(ip)
                        if usable(IpAddr::V4(ip))
                            && physical_for_addr(&name, IpAddr::V4(ip))
                            && seen_v4.insert((name.clone(), ip)) =>
                    {
                        let netmask = match net_addr.netmask() {
                            IpAddr::V4(mask) if !mask.is_unspecified() => Some(mask),
                            _ => None,
                        };
                        out.ipv4.push(V4IfaceAddr {
                            name: name.clone(),
                            ip,
                            if_index,
                            netmask,
                        });
                    }
                    IpAddr::V6(ip)
                        if usable(IpAddr::V6(ip))
                            && physical_for_addr(&name, IpAddr::V6(ip))
                            && seen_v6.insert((name.clone(), ip)) =>
                    {
                        out.ipv6.push(V6IfaceAddr {
                            name: name.clone(),
                            ip,
                            if_index,
                        });
                    }
                    _ => {}
                }
            }
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let route_metrics = std::fs::read_to_string("/proc/net/route")
            .ok()
            .map(|t| parse_linux_default_route_metrics(&t))
            .unwrap_or_default();
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let route_metrics: std::collections::HashMap<String, u32> =
            std::collections::HashMap::new();
        let route_key = |ifname: &str| -> (u8, u32) {
            route_metrics
                .get(ifname)
                .copied()
                .map_or((1u8, u32::MAX), |m| (0u8, m))
        };
        let iface_rank = unix_iface_rank;
        out.ipv4.sort_by(|a, b| {
            (route_key(&a.name), iface_rank(&a.name), &a.name, a.ip).cmp(&(
                route_key(&b.name),
                iface_rank(&b.name),
                &b.name,
                b.ip,
            ))
        });
        out.ipv6.sort_by(|a, b| {
            (
                u8::from(!is_global_ipv6(a.ip)),
                route_key(&a.name),
                iface_rank(&a.name),
                &a.name,
                a.ip,
            )
                .cmp(&(
                    u8::from(!is_global_ipv6(b.ip)),
                    route_key(&b.name),
                    iface_rank(&b.name),
                    &b.name,
                    b.ip,
                ))
        });
        out
    }
}

#[cfg(any(target_os = "linux", target_os = "android", test))]
fn parse_linux_default_route_metrics(table: &str) -> std::collections::HashMap<String, u32> {
    let mut metrics = std::collections::HashMap::new();
    for line in table.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 8
            && cols[1] == "00000000"
            && cols[7] == "00000000"
            && (physical(cols[0]) || is_ppp_interface(cols[0]))
        {
            let Ok(flags) = u32::from_str_radix(cols[3], 16) else {
                continue;
            };
            let Ok(gw_raw) = u32::from_str_radix(cols[2], 16) else {
                continue;
            };
            // RTF_UP (0x1) | RTF_GATEWAY (0x2)
            if (flags & 0x3) == 0x3 && gw_raw != 0 {
                let metric = cols[6].parse::<u32>().unwrap_or(0);
                metrics
                    .entry(cols[0].to_owned())
                    .and_modify(|m: &mut u32| *m = (*m).min(metric))
                    .or_insert(metric);
            }
        }
    }
    metrics
}

#[cfg(any(not(windows), test))]
fn unix_iface_rank(name: &str) -> u8 {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("eth") || lower.starts_with("en") {
        0
    } else if lower.starts_with("wlan")
        || lower.starts_with("wlp")
        || lower.starts_with("wlo")
    {
        1
    } else if lower.starts_with("v4-rmnet")
        || lower.starts_with("rmnet_data")
        || lower.starts_with("ccmni")
    {
        2
    } else {
        3
    }
}

#[allow(dead_code)]
pub(crate) fn first_physical_ipv4() -> Option<Ipv4Addr> {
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

pub(crate) fn default_ipv4_gateway() -> Option<Ipv4Addr> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
                NetworkManagement::{
                IpHelper::{
                    GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST,
                    GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST, IF_TYPE_SOFTWARE_LOOPBACK,
                    IF_TYPE_TUNNEL, IP_ADAPTER_ADDRESSES_LH,
                },
                Ndis::IfOperStatusUp,
            },
            Networking::WinSock::{AF_INET, SOCKADDR_IN},
        };

        let flags = GAA_FLAG_INCLUDE_GATEWAYS
            | GAA_FLAG_SKIP_ANYCAST
            | GAA_FLAG_SKIP_MULTICAST
            | GAA_FLAG_SKIP_DNS_SERVER;
        let buf = adapter_buffer(AF_INET as u32, flags)?;
        let mut best: Option<((bool, u32), Ipv4Addr)> = None;
        let mut adapter = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !adapter.is_null() {
            let entry = unsafe { &*adapter };
            if entry.OperStatus == IfOperStatusUp
                && entry.IfType != IF_TYPE_SOFTWARE_LOOPBACK
                && entry.IfType != IF_TYPE_TUNNEL
            {
                let name = unsafe { decode_wide_cstr(entry.FriendlyName) };
                let desc = unsafe { decode_wide_cstr(entry.Description) };
                if !name.is_empty()
                    && physical(&name)
                    && !windows_description_is_vpn_or_local_virtual(&desc)
                {
                    let mut gw = entry.FirstGatewayAddress;
                    while !gw.is_null() {
                        let g = unsafe { &*gw };
                        let sa = g.Address.lpSockaddr;
                        if !sa.is_null()
                            && unsafe { (*sa).sa_family } == AF_INET
                            && (g.Address.iSockaddrLength as usize)
                                >= std::mem::size_of::<SOCKADDR_IN>()
                        {
                            let sin = unsafe { &*(sa.cast::<SOCKADDR_IN>()) };
                            let ip = Ipv4Addr::from(
                                unsafe { sin.sin_addr.S_un.S_addr }.to_ne_bytes(),
                            );
                            if !ip.is_unspecified() && !ip.is_loopback() {
                                let rank = (windows_description_is_vm_virtual(&desc), entry.Ipv4Metric);
                                if best.is_none_or(|(old, _)| rank < old) {
                                    best = Some((rank, ip));
                                }
                            }
                        }
                        gw = g.Next;
                    }
                }
            }
            adapter = entry.Next;
        }
        best.map(|(_, ip)| ip)
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        if let Ok(table) = std::fs::read_to_string("/proc/net/route") {
            for line in table.lines().skip(1) {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 4
                    && cols[1] == "00000000"
                    && (physical(cols[0]) || is_ppp_interface(cols[0]))
                {
                    if let Ok(flags) = u32::from_str_radix(cols[3], 16) {
                        if (flags & 0x2) != 0 {
                            if let Ok(raw) = u32::from_str_radix(cols[2], 16) {
                                let ip = Ipv4Addr::from(raw.to_le_bytes());
                                if !ip.is_unspecified() {
                                    return Some(ip);
                                }
                            }
                        }
                    }
                }
            }
        }
        None
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        // Verified against Darwin <net/route.h> & <sys/sysctl.h>.
        const NET_RT_FLAGS: libc::c_int = 2;
        const RTF_UP: i32 = 0x1;
        const RTF_GATEWAY: i32 = 0x2;
        const RTAX_DST: usize = 0;
        const RTAX_GATEWAY: usize = 1;
        const RTAX_NETMASK: usize = 2;
        const RTAX_MAX: usize = 8;
        const RT_MSGHDR_LEN: usize = 92;

        let mut mib: [libc::c_int; 6] = [
            libc::CTL_NET,
            libc::PF_ROUTE,
            0,
            libc::AF_INET,
            NET_RT_FLAGS,
            RTF_GATEWAY,
        ];
        let mut needed: libc::size_t = 0;
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as u32,
                std::ptr::null_mut(),
                &mut needed,
                std::ptr::null_mut(),
                0,
            )
        } != 0
            || needed < RT_MSGHDR_LEN
        {
            return None;
        }
        let mut buf = vec![0u8; needed + 1024];
        let mut len = buf.len();
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as u32,
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        } != 0
        {
            return None;
        }
        buf.truncate(len);

        let roundup = |sa_len: usize| -> usize {
            if sa_len > 0 {
                1 + ((sa_len - 1) | 3)
            } else {
                4
            }
        };

        let mut fallback: Option<Ipv4Addr> = None;
        let mut off = 0usize;
        while off + RT_MSGHDR_LEN <= buf.len() {
            let msglen = u16::from_ne_bytes([buf[off], buf[off + 1]]) as usize;
            if msglen < RT_MSGHDR_LEN || off + msglen > buf.len() {
                break;
            }
            let rtm_index = u16::from_ne_bytes([buf[off + 4], buf[off + 5]]);
            let rtm_flags =
                i32::from_ne_bytes([buf[off + 8], buf[off + 9], buf[off + 10], buf[off + 11]]);
            let rtm_addrs =
                i32::from_ne_bytes([buf[off + 12], buf[off + 13], buf[off + 14], buf[off + 15]]);
            let rec_end = off + msglen;
            let mut sp = off + RT_MSGHDR_LEN;
            let mut dst: Option<&[u8]> = None;
            let mut gw: Option<&[u8]> = None;
            let mut mask: Option<&[u8]> = None;
            for idx in 0..RTAX_MAX {
                if (rtm_addrs & (1 << idx)) == 0 {
                    continue;
                }
                if sp + 2 > rec_end {
                    break;
                }
                let sa_len = buf[sp] as usize;
                let step = roundup(sa_len);
                let end = (sp + sa_len.max(2)).min(rec_end);
                let slice = &buf[sp..end];
                match idx {
                    RTAX_DST => dst = Some(slice),
                    RTAX_GATEWAY => gw = Some(slice),
                    RTAX_NETMASK => mask = Some(slice),
                    _ => {}
                }
                sp = sp.saturating_add(step);
            }
            if (rtm_flags & (RTF_UP | RTF_GATEWAY)) == (RTF_UP | RTF_GATEWAY) {
                if let (Some(d), Some(g)) = (dst, gw) {
                    let dst_is_default = d.len() >= 8
                        && d[1] as i32 == libc::AF_INET
                        && d[4..8] == [0, 0, 0, 0];
                    let mask_is_default = match mask {
                        None => true,
                        Some(m) if m[0] == 0 || m.len() <= 4 => true,
                        Some(m) if m.len() >= 8 => m[4..8] == [0, 0, 0, 0],
                        Some(m) => m[4..].iter().all(|&b| b == 0),
                    };
                    if dst_is_default && mask_is_default && g.len() >= 8 && g[1] as i32 == libc::AF_INET {
                        let gw_ip = Ipv4Addr::new(g[4], g[5], g[6], g[7]);
                        if !gw_ip.is_unspecified() && !gw_ip.is_loopback() {
                            let mut name_buf = [0 as libc::c_char; libc::IF_NAMESIZE];
                            let is_phys = if rtm_index != 0 {
                                let p = unsafe {
                                    libc::if_indextoname(rtm_index as u32, name_buf.as_mut_ptr())
                                };
                                !p.is_null()
                                    && unsafe { std::ffi::CStr::from_ptr(p) }
                                        .to_str()
                                        .is_ok_and(physical)
                            } else {
                                false
                            };
                            if is_phys {
                                return Some(gw_ip);
                            }
                            if fallback.is_none() {
                                fallback = Some(gw_ip);
                            }
                        }
                    }
                }
            }
            off += msglen;
        }
        fallback
    }
    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios"
    )))]
    {
        None
    }
}

const DIRECT_DNS_WAVES: &[(&[Ipv4Addr], u64)] = &[
    (&[Ipv4Addr::new(223, 5, 5, 5), Ipv4Addr::new(119, 29, 29, 29)], 700),
    (&[Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(8, 8, 8, 8)], 900),
];

pub(crate) fn encode_dns_query(host: &str, txid: u16, qtype: u16) -> Option<Vec<u8>> {
    let trimmed = host.trim().trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 253 {
        return None;
    }
    let mut pkt = Vec::with_capacity(12 + trimmed.len() + 6);
    pkt.extend_from_slice(&txid.to_be_bytes());
    pkt.extend_from_slice(&0x0100u16.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        pkt.push(label.len() as u8);
        pkt.extend_from_slice(label.as_bytes());
    }
    pkt.push(0);
    pkt.extend_from_slice(&qtype.to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes());
    Some(pkt)
}

pub(crate) fn encode_dns_a_query(host: &str, txid: u16) -> Option<Vec<u8>> {
    encode_dns_query(host, txid, 1)
}

fn skip_dns_name(pkt: &[u8], mut pos: usize) -> Option<usize> {
    let mut hops = 0usize;
    loop {
        if pos >= pkt.len() || hops > 64 {
            return None;
        }
        let len = pkt[pos];
        if len == 0 {
            return Some(pos + 1);
        }
        if len & 0xc0 == 0xc0 {
            if pos + 2 > pkt.len() {
                return None;
            }
            return Some(pos + 2);
        }
        if len & 0xc0 != 0 {
            return None;
        }
        pos = pos.checked_add(1 + len as usize)?;
        hops += 1;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DirectDnsOutcome<T> {
    Found(T),
    NoRecord,
    Ignore,
}

pub(crate) fn parse_dns_a_response_outcome(pkt: &[u8], txid: u16) -> DirectDnsOutcome<Ipv4Addr> {
    if pkt.len() < 12 || u16::from_be_bytes([pkt[0], pkt[1]]) != txid {
        return DirectDnsOutcome::Ignore;
    }
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    if (flags & 0x8000) == 0 {
        return DirectDnsOutcome::Ignore;
    }
    let rcode = flags & 0x000f;
    if rcode == 3 {
        return DirectDnsOutcome::NoRecord;
    }
    if rcode != 0 {
        return DirectDnsOutcome::Ignore;
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
    let ancount = u16::from_be_bytes([pkt[6], pkt[7]]) as usize;
    let mut pos = 12usize;
    for _ in 0..qdcount {
        let Some(next) = skip_dns_name(pkt, pos).and_then(|p| p.checked_add(4)) else {
            return DirectDnsOutcome::Ignore;
        };
        if next > pkt.len() {
            return DirectDnsOutcome::Ignore;
        }
        pos = next;
    }
    for _ in 0..ancount {
        let Some(name_end) = skip_dns_name(pkt, pos) else {
            return DirectDnsOutcome::Ignore;
        };
        pos = name_end;
        if pos + 10 > pkt.len() {
            return DirectDnsOutcome::Ignore;
        }
        let rtype = u16::from_be_bytes([pkt[pos], pkt[pos + 1]]);
        let rclass = u16::from_be_bytes([pkt[pos + 2], pkt[pos + 3]]);
        let rdlength = u16::from_be_bytes([pkt[pos + 8], pkt[pos + 9]]) as usize;
        pos += 10;
        let Some(rdata_end) = pos.checked_add(rdlength) else {
            return DirectDnsOutcome::Ignore;
        };
        if rdata_end > pkt.len() {
            return DirectDnsOutcome::Ignore;
        }
        if rtype == 1 && rclass == 1 && rdlength == 4 {
            let ip = Ipv4Addr::new(pkt[pos], pkt[pos + 1], pkt[pos + 2], pkt[pos + 3]);
            if usable(IpAddr::V4(ip)) {
                return DirectDnsOutcome::Found(ip);
            }
        }
        pos = rdata_end;
    }
    if ancount == 0 {
        DirectDnsOutcome::NoRecord
    } else {
        // Answer section contained only unusable/fake-IP A records, CNAMEs, or non-A records;
        // keep falling back to subsequent DNS waves instead of aborting early.
        DirectDnsOutcome::Ignore
    }
}

pub(crate) fn parse_dns_a_response(pkt: &[u8], txid: u16) -> Option<Ipv4Addr> {
    match parse_dns_a_response_outcome(pkt, txid) {
        DirectDnsOutcome::Found(ip) => Some(ip),
        DirectDnsOutcome::NoRecord | DirectDnsOutcome::Ignore => None,
    }
}

fn matches_dns_request(packet: &[u8], query: &[u8], peer: SocketAddr, servers: &[Ipv4Addr]) -> bool {
    let SocketAddr::V4(peer) = peer else { return false };
    peer.port() == 53 && servers.contains(peer.ip()) &&
        packet.get(4..6) == Some(&[0, 1]) &&
        packet.get(12..query.len()).is_some_and(|question| question.eq_ignore_ascii_case(&query[12..]))
}

pub(crate) fn parse_dns_aaaa_response_outcome(pkt: &[u8], txid: u16) -> DirectDnsOutcome<Ipv6Addr> {
    if pkt.len() < 12 || u16::from_be_bytes([pkt[0], pkt[1]]) != txid {
        return DirectDnsOutcome::Ignore;
    }
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    if (flags & 0x8000) == 0 {
        return DirectDnsOutcome::Ignore;
    }
    let rcode = flags & 0x000f;
    if rcode == 3 {
        return DirectDnsOutcome::NoRecord;
    }
    if rcode != 0 {
        return DirectDnsOutcome::Ignore;
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
    let ancount = u16::from_be_bytes([pkt[6], pkt[7]]) as usize;
    let mut pos = 12usize;
    for _ in 0..qdcount {
        let Some(next) = skip_dns_name(pkt, pos).and_then(|p| p.checked_add(4)) else {
            return DirectDnsOutcome::Ignore;
        };
        if next > pkt.len() {
            return DirectDnsOutcome::Ignore;
        }
        pos = next;
    }
    for _ in 0..ancount {
        let Some(name_end) = skip_dns_name(pkt, pos) else {
            return DirectDnsOutcome::Ignore;
        };
        pos = name_end;
        if pos + 10 > pkt.len() {
            return DirectDnsOutcome::Ignore;
        }
        let rtype = u16::from_be_bytes([pkt[pos], pkt[pos + 1]]);
        let rclass = u16::from_be_bytes([pkt[pos + 2], pkt[pos + 3]]);
        let rdlength = u16::from_be_bytes([pkt[pos + 8], pkt[pos + 9]]) as usize;
        pos += 10;
        let Some(rdata_end) = pos.checked_add(rdlength) else {
            return DirectDnsOutcome::Ignore;
        };
        if rdata_end > pkt.len() {
            return DirectDnsOutcome::Ignore;
        }
        if rtype == 28 && rclass == 1 && rdlength == 16 {
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&pkt[pos..pos + 16]);
            let ip = Ipv6Addr::from(octets);
            if is_global_ipv6(ip) {
                return DirectDnsOutcome::Found(ip);
            }
        }
        pos = rdata_end;
    }
    if ancount == 0 {
        DirectDnsOutcome::NoRecord
    } else {
        // Answer section contained only non-global IPv6, CNAME, or non-AAAA records;
        // keep falling back to subsequent DNS waves instead of aborting early.
        DirectDnsOutcome::Ignore
    }
}

#[allow(dead_code)]
pub(crate) fn parse_dns_aaaa_response(pkt: &[u8], txid: u16) -> Option<Ipv6Addr> {
    match parse_dns_aaaa_response_outcome(pkt, txid) {
        DirectDnsOutcome::Found(ip) => Some(ip),
        DirectDnsOutcome::NoRecord | DirectDnsOutcome::Ignore => None,
    }
}

pub(crate) async fn resolve_ipv6_via_direct_dns_outcome(
    sock: &tokio::net::UdpSocket,
    host: &str,
    port: u16,
) -> DirectDnsOutcome<SocketAddr> {
    let mut txid_bytes = [0u8; 2];
    rand::thread_rng().fill_bytes(&mut txid_bytes);
    let txid = u16::from_be_bytes(txid_bytes);
    let Some(query) = encode_dns_query(host, txid, 28) else {
        return DirectDnsOutcome::NoRecord;
    };
    let mut buf = [0u8; 512];
    for &(servers, wait_ms) in DIRECT_DNS_WAVES {
        let mut sent_any = false;
        for &dns_ip in servers {
            if sock.send_to(&query, SocketAddr::from((dns_ip, 53))).await.is_ok() {
                sent_any = true;
            }
        }
        if !sent_any {
            continue;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, sock.recv_from(&mut buf)).await {
                Ok(Ok((n, peer))) => {
                    if !matches_dns_request(&buf[..n], &query, peer, servers) {
                        continue;
                    }
                    match parse_dns_aaaa_response_outcome(&buf[..n], txid) {
                        DirectDnsOutcome::Found(ip) => {
                            return DirectDnsOutcome::Found(SocketAddr::new(IpAddr::V6(ip), port));
                        }
                        DirectDnsOutcome::NoRecord => return DirectDnsOutcome::NoRecord,
                        DirectDnsOutcome::Ignore => continue,
                    }
                }
                Ok(Err(ref err)) => match classify_udp_recv_error(err) {
                    UdpRecvErrorClass::Transient => continue,
                    UdpRecvErrorClass::NetworkDown => {
                        tokio::time::sleep(UDP_RECV_NETWORK_DOWN_BACKOFF.min(remaining)).await;
                        continue;
                    }
                    UdpRecvErrorClass::Fatal => break,
                },
                Err(_) => break,
            }
        }
    }
    DirectDnsOutcome::Ignore
}

#[allow(dead_code)]
pub(crate) async fn resolve_ipv6_via_direct_dns(
    sock: &tokio::net::UdpSocket,
    host: &str,
    port: u16,
) -> Option<SocketAddr> {
    match resolve_ipv6_via_direct_dns_outcome(sock, host, port).await {
        DirectDnsOutcome::Found(addr) => Some(addr),
        DirectDnsOutcome::NoRecord | DirectDnsOutcome::Ignore => None,
    }
}

pub(crate) async fn resolve_ipv4_via_direct_dns_outcome(
    sock: &tokio::net::UdpSocket,
    host: &str,
    port: u16,
) -> DirectDnsOutcome<SocketAddr> {
    let mut txid_bytes = [0u8; 2];
    rand::thread_rng().fill_bytes(&mut txid_bytes);
    let txid = u16::from_be_bytes(txid_bytes);
    let Some(query) = encode_dns_a_query(host, txid) else {
        return DirectDnsOutcome::NoRecord;
    };
    let mut buf = [0u8; 512];
    for &(servers, wait_ms) in DIRECT_DNS_WAVES {
        let mut sent_any = false;
        for &dns_ip in servers {
            if sock.send_to(&query, SocketAddr::from((dns_ip, 53))).await.is_ok() {
                sent_any = true;
            }
        }
        if !sent_any {
            continue;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            match tokio::time::timeout(remaining, sock.recv_from(&mut buf)).await {
                Ok(Ok((n, peer))) => {
                    if !matches_dns_request(&buf[..n], &query, peer, servers) {
                        continue;
                    }
                    match parse_dns_a_response_outcome(&buf[..n], txid) {
                        DirectDnsOutcome::Found(ip) => {
                            return DirectDnsOutcome::Found(SocketAddr::new(IpAddr::V4(ip), port));
                        }
                        DirectDnsOutcome::NoRecord => return DirectDnsOutcome::NoRecord,
                        DirectDnsOutcome::Ignore => continue,
                    }
                }
                Ok(Err(ref err)) => match classify_udp_recv_error(err) {
                    UdpRecvErrorClass::Transient => continue,
                    UdpRecvErrorClass::NetworkDown => {
                        tokio::time::sleep(UDP_RECV_NETWORK_DOWN_BACKOFF.min(remaining)).await;
                        continue;
                    }
                    UdpRecvErrorClass::Fatal => break,
                },
                Err(_) => break,
            }
        }
    }
    DirectDnsOutcome::Ignore
}

pub(crate) async fn resolve_ipv4_via_direct_dns(
    sock: &tokio::net::UdpSocket,
    host: &str,
    port: u16,
) -> Option<SocketAddr> {
    match resolve_ipv4_via_direct_dns_outcome(sock, host, port).await {
        DirectDnsOutcome::Found(addr) => Some(addr),
        DirectDnsOutcome::NoRecord | DirectDnsOutcome::Ignore => None,
    }
}

#[cfg(all(test, windows))]
mod adapter_tests {
    use super::*;
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};

    #[test]
    fn reads_only_a_complete_adapter_snapshot() {
        let mut attempts = 0;
        assert!(query_adapter_buffer(|_, size| {
            attempts += 1;
            *size += 1024;
            ERROR_BUFFER_OVERFLOW
        }).is_none());
        assert_eq!(attempts, 4);

        let mut attempts = 0;
        let storage = query_adapter_buffer(|head, size| {
            attempts += 1;
            assert!(head.is_aligned());
            if attempts == 1 {
                *size += 1024;
                return ERROR_BUFFER_OVERFLOW;
            }
            NO_ERROR
        });
        assert!(storage.is_some());
        assert_eq!(attempts, 2);
    }
}

#[cfg(test)]
mod dns_request_tests {
    use super::*;

    #[test]
    fn selected_server_and_question_match_the_outstanding_lookup() {
        let servers = [Ipv4Addr::LOCALHOST];
        let peer = SocketAddr::from((servers[0], 53));
        let query = encode_dns_a_query("local.example", 1).unwrap();
        let answer = encode_dns_a_query("LOCAL.example", 1).unwrap();
        assert!(matches_dns_request(&answer, &query, peer, &servers));
        assert!(!matches_dns_request(&answer, &query, SocketAddr::from((servers[0], 54)), &servers));
        assert!(!matches_dns_request(&answer, &query, peer, &[]));
        let other = encode_dns_a_query("other.example", 1).unwrap();
        assert!(!matches_dns_request(&other, &query, peer, &servers));
    }

    #[test]
    fn android_interface_filtering_and_ranking() {
        for excluded in [
            "r_rmnet_data0",
            "epdg0",
            "swlan0",
            "p2p0",
            "ap0",
            "ap1",
            "vmenet0",
            "feth0",
            "zt3j2k4l5m",
            "cni0",
            "flannel.1",
            "podman0",
            "ims0",
            "v4-epdg0",
        ] {
            assert!(!physical(excluded), "{excluded} should be excluded");
        }
        for allowed in ["eth0", "enp3s0", "wlan0", "wlp2s0", "wlo1", "v4-rmnet_data0", "rmnet_data1", "ccmni0", "en0"] {
            assert!(physical(allowed), "{allowed} should be allowed");
        }
        assert_eq!(unix_iface_rank("eth0"), 0);
        assert_eq!(unix_iface_rank("en0"), 0);
        assert_eq!(unix_iface_rank("enp3s0"), 0);
        assert_eq!(unix_iface_rank("wlan0"), 1);
        assert_eq!(unix_iface_rank("wlp2s0"), 1);
        assert_eq!(unix_iface_rank("wlo1"), 1);
        assert_eq!(unix_iface_rank("v4-rmnet_data0"), 2);
        assert_eq!(unix_iface_rank("rmnet_data0"), 2);
        assert_eq!(unix_iface_rank("ccmni0"), 2);
        assert_eq!(unix_iface_rank("pdp_ip0"), 3);

        let sample_route = "\
Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT
tun0\t00000000\t010012C6\t0003\t0\t0\t50\t00000000\t0\t0\t0
wlan0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0
eth0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0
enp4s0\t0002A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0
";
        let metrics = parse_linux_default_route_metrics(sample_route);
        assert!(!metrics.contains_key("tun0"), "virtual tun0 must be ignored");
        assert!(!metrics.contains_key("enp4s0"), "link-only subnet route is not default route");
        assert_eq!(metrics.get("eth0"), Some(&100));
        assert_eq!(metrics.get("wlan0"), Some(&600));
    }

    #[test]
    fn windows_virtual_and_vpn_adapters_are_excluded() {
        for excluded in [
            "Radmin VPN",
            "radmin0",
            "本地连接* 2",
            "本地连接* 11",
            "Local Area Connection* 10",
            "Hamachi",
            "NordLynx",
            "Mullvad",
            "Tailscale",
            "ZeroTier One",
            "SSTAP 1",
            "蓝牙网络连接",
            "Bluetooth Network Connection",
            "EasyTier",
            "vEthernet (WSL)",
            "vEthernet (WSL (Hyper-V firewall))",
        ] {
            assert!(!physical(excluded), "{excluded} should be excluded");
        }
        for allowed in ["WLAN", "Wi-Fi", "以太网", "Ethernet", "Ethernet 2"] {
            assert!(physical(allowed), "{allowed} should be allowed");
        }
        for virtual_desc in [
            "Wintun Userspace Tunnel",
            "TAP-Windows Adapter V9",
            "SSTap Tunnel Adapter",
            "Microsoft Wi-Fi Direct Virtual Adapter",
            "Hyper-V Virtual Ethernet Adapter",
            "Radmin VPN",
            "Bluetooth Device (Personal Area Network)",
        ] {
            assert!(
                windows_description_is_virtual(virtual_desc),
                "{virtual_desc} should be flagged virtual"
            );
        }
        for real_desc in [
            "Intel(R) Wi-Fi 6E AX211 160MHz",
            "Realtek PCIe 2.5GbE Family Controller",
            "Killer E3100G 2.5 Gigabit Ethernet Controller",
        ] {
            assert!(
                !windows_description_is_virtual(real_desc),
                "{real_desc} should be allowed"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn transient_udp_recv_error_covers_windows_wsa_codes() {
        for code in [10040, 10049, 10050, 10051, 10052, 10054, 10055, 10061, 10065] {
            assert!(is_transient_udp_recv_error(&io::Error::from_raw_os_error(
                code
            )));
        }
    }

    #[test]
    fn classifies_udp_recv_errors_into_transient_network_down_and_fatal() {
        for kind in [
            io::ErrorKind::WouldBlock,
            io::ErrorKind::Interrupted,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::ConnectionRefused,
            io::ErrorKind::ConnectionAborted,
        ] {
            assert_eq!(
                classify_udp_recv_error(&io::Error::from(kind)),
                UdpRecvErrorClass::Transient
            );
        }
        for kind in [
            io::ErrorKind::NetworkDown,
            io::ErrorKind::NetworkUnreachable,
            io::ErrorKind::HostUnreachable,
            io::ErrorKind::AddrNotAvailable,
        ] {
            assert_eq!(
                classify_udp_recv_error(&io::Error::from(kind)),
                UdpRecvErrorClass::NetworkDown
            );
        }
        assert_eq!(
            classify_udp_recv_error(&io::Error::from(io::ErrorKind::PermissionDenied)),
            UdpRecvErrorClass::Fatal
        );
        #[cfg(windows)]
        {
            for code in [10049, 10050, 10051, 10052, 10065] {
                assert_eq!(
                    classify_udp_recv_error(&io::Error::from_raw_os_error(code)),
                    UdpRecvErrorClass::NetworkDown,
                    "WSA {code} should be NetworkDown"
                );
            }
            for code in [996, 997, 10035, 10036, 10037, 10040, 10054, 10055, 10061] {
                assert_eq!(
                    classify_udp_recv_error(&io::Error::from_raw_os_error(code)),
                    UdpRecvErrorClass::Transient,
                    "WSA {code} should be Transient"
                );
            }
        }
        #[cfg(unix)]
        {
            for code in [
                libc::ENETDOWN,
                libc::ENETUNREACH,
                libc::EHOSTDOWN,
                libc::EHOSTUNREACH,
                libc::EADDRNOTAVAIL,
            ] {
                assert_eq!(
                    classify_udp_recv_error(&io::Error::from_raw_os_error(code)),
                    UdpRecvErrorClass::NetworkDown,
                    "errno {code} should be NetworkDown"
                );
            }
            for code in [libc::ENOBUFS, libc::EMSGSIZE] {
                assert_eq!(
                    classify_udp_recv_error(&io::Error::from_raw_os_error(code)),
                    UdpRecvErrorClass::Transient,
                    "errno {code} should be Transient"
                );
            }
        }
    }

    #[test]
    fn ppp_allows_global_public_ip_and_macos_prefers_wired_over_en0() {
        assert!(physical_for_addr(
            "ppp0",
            IpAddr::V4(Ipv4Addr::new(203, 0, 113, 42))
        ));
        assert!(physical_for_addr(
            "ppp0",
            IpAddr::V6("240e:1234::1".parse().unwrap())
        ));
        assert!(!physical_for_addr(
            "ppp0",
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 2))
        ));
        assert!(!physical_for_addr(
            "ppp0",
            IpAddr::V4(Ipv4Addr::new(100, 64, 1, 2))
        ));
        assert!(!physical_for_addr(
            "tun0",
            IpAddr::V4(Ipv4Addr::new(203, 0, 113, 42))
        ));

        // macOS: wired Ethernet en5/en6 sorts ahead of Wi-Fi en0, which sorts ahead of pdp_ip0.
        assert!(apple_iface_sort_key("en5", true) < apple_iface_sort_key("en0", true));
        assert!(apple_iface_sort_key("en6", true) < apple_iface_sort_key("en0", true));
        assert!(apple_iface_sort_key("en0", true) < apple_iface_sort_key("pdp_ip0", true));
        // iOS: en0 (Wi-Fi) sorts ahead of pdp_ip0 (cellular).
        assert!(apple_iface_sort_key("en0", false) < apple_iface_sort_key("pdp_ip0", false));
    }

    #[test]
    fn ula_fc00_is_filtered_from_wan_usable_but_allowed_for_lan_hints() {
        for ula in [
            "fc00::1",
            "fc00:198:18::1",
            "fd00::8",
            "fd12:3456:789a::1",
            "2001:2::1", // RFC 5180 benchmarking / Fake-IP
            "fe80::1",
        ] {
            let ip: Ipv6Addr = ula.parse().unwrap();
            assert!(!usable(IpAddr::V6(ip)), "WAN usable() must reject {ula}");
        }
        for global in ["240e:1234::1", "2001:4860:4860::8888", "2606:4700::1111"] {
            let ip: Ipv6Addr = global.parse().unwrap();
            assert!(usable(IpAddr::V6(ip)), "WAN usable() must accept {global}");
            assert!(usable_lan(IpAddr::V6(ip)));
        }
        assert!(usable_lan(IpAddr::V6("fc00::1".parse().unwrap())));
        assert!(usable_lan(IpAddr::V6("fd00::8".parse().unwrap())));
        assert!(!usable_lan(IpAddr::V6("fe80::1".parse().unwrap())));
    }

    #[test]
    fn dns_fake_ip_answer_returns_ignore_while_empty_answer_returns_no_record() {
        let txid: u16 = 0x1234;
        let mut fake_ip_pkt = vec![
            0x12, 0x34, 0x81, 0x80, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
        ];
        fake_ip_pkt.extend_from_slice(&[
            0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x00, 0x3c, 0x00, 0x04, 198, 18, 0, 1,
        ]);
        assert_eq!(
            parse_dns_a_response_outcome(&fake_ip_pkt, txid),
            DirectDnsOutcome::Ignore
        );

        let nodata_pkt = vec![
            0x12, 0x34, 0x81, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        assert_eq!(
            parse_dns_a_response_outcome(&nodata_pkt, txid),
            DirectDnsOutcome::NoRecord
        );
    }

    #[test]
    fn physical_and_windows_desc_filter_sstap_and_proxy_tun_adapters() {
        for virt in [
            "SSTAP 1",
            "sstap0",
            "Netch",
            "nekoray-tun",
            "tun2socks",
            "v2rayN-TUN",
        ] {
            assert!(!physical(virt), "expected {virt} to be filtered as virtual");
        }
        for phys in ["Ethernet", "WLAN", "en0", "eth0", "以太网"] {
            assert!(physical(phys), "expected {phys} to remain physical");
        }
        assert!(windows_description_is_vpn_or_local_virtual("TAP-Windows Adapter V9"));
        assert!(windows_description_is_vpn_or_local_virtual("SSTAP Virtual Adapter"));
        assert!(windows_description_is_vpn_or_local_virtual("Netch Tun Adapter"));
        assert!(!windows_description_is_vpn_or_local_virtual("Realtek PCIe 2.5GbE Family Controller"));
    }
}
