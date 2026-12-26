use crate::{
    identity::{certificate, Identity},
    listener::HostAddress,
};
use anyhow::{anyhow, Result};
use rustls::{
    crypto::{ring, verify_tls12_signature, verify_tls13_signature, WebPkiSupportedAlgorithms},
    pki_types::{CertificateDer, UnixTime},
    server::{
        danger::{ClientCertVerified, ClientCertVerifier},
        NoServerSessionStorage, WebPkiClientVerifier,
    },
    CertificateError, DigitallySignedStruct, DistinguishedName, Error as TlsError, RootCertStore,
    ServerConfig, SignatureScheme,
};
use std::{
    ffi::CStr,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    ptr,
    sync::Arc,
};
use x509_parser::parse_x509_certificate;

pub(crate) const AUTHENTICATE: u8 = 1;
pub(crate) const DISCOVER: u8 = 2;
pub(crate) const TLS_HANDSHAKE: u8 = 22;

pub(crate) fn host_spki(identity: &Identity) -> Result<Vec<u8>> {
    let der = certificate(&identity.public_pem)?;
    let (_, certificate) =
        parse_x509_certificate(&der).map_err(|_| anyhow!("invalid Host certificate"))?;
    Ok(certificate.public_key().raw.to_vec())
}

pub(crate) fn tls(identity: &Identity) -> Result<Arc<ServerConfig>> {
    let provider = Arc::new(ring::default_provider());
    let resolver = identity.admin_tls()?.cert_resolver.clone();
    let verifier = Arc::new(CandidateCert(provider.signature_verification_algorithms));
    let mut settings = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_client_cert_verifier(verifier)
        .with_cert_resolver(resolver);
    settings.session_storage = Arc::new(NoServerSessionStorage {});
    settings.send_tls13_tickets = 0;
    Ok(Arc::new(settings))
}

/// A candidate proves possession of its streaming certificate here. It still
/// needs an access challenge before its certificate becomes an admitted identity.
#[derive(Debug)]
struct CandidateCert(WebPkiSupportedAlgorithms);

impl ClientCertVerifier for CandidateCert {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        cert: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        now: UnixTime,
    ) -> Result<ClientCertVerified, TlsError> {
        // Apply the same trust/usage checks a streaming TLS connection will
        // apply after this exact certificate has been enrolled as its own root.
        let mut roots = RootCertStore::empty();
        roots.add(cert.clone().into_owned())?;
        let provider = Arc::new(ring::default_provider());
        let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .map_err(|_| TlsError::InvalidCertificate(CertificateError::BadEncoding))?;
        verifier.verify_client_cert(cert, intermediates, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(message, cert, signed, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(message, cert, signed, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.supported_schemes()
    }
}

pub(crate) fn local_route(local: HostAddress, remote: HostAddress) -> bool {
    match (local.with_port(0), remote.with_port(0)) {
        (SocketAddr::V4(local), SocketAddr::V4(remote)) => {
            let (local, remote) = (*local.ip(), *remote.ip());
            (local.is_loopback() && remote.is_loopback())
                || (is_local_ipv4(local)
                    && is_local_ipv4(remote)
                    && local_ipv4_interfaces().contains(&local))
        }
        (SocketAddr::V6(local), SocketAddr::V6(remote)) => {
            (local.ip().is_loopback() && remote.ip().is_loopback())
                || InterfaceList::open().is_some_and(|interfaces| {
                    interfaces.iter().any(|interface| {
                        local_ipv6_interface(interface).is_some_and(|(address, mask, index)| {
                            address == *local.ip()
                                && ipv6_route_allowed(
                                    address,
                                    local.scope_id(),
                                    *remote.ip(),
                                    remote.scope_id(),
                                    mask,
                                    index,
                                )
                        })
                    })
                })
        }
        _ => false,
    }
}

fn is_local_ipv4(address: Ipv4Addr) -> bool {
    address.is_private() || address.is_link_local() || is_tailscale_ipv4(address)
}

fn ipv6_route_allowed(
    local: Ipv6Addr,
    local_scope: u32,
    remote: Ipv6Addr,
    remote_scope: u32,
    mask: u128,
    index: u32,
) -> bool {
    if local.is_unicast_link_local() {
        return remote.is_unicast_link_local()
            && local_scope == index
            && remote_scope == index
            && same_ipv6_subnet(local, remote, mask);
    }
    if same_ipv6_subnet(local, remote, mask) {
        return true;
    }
    (local.is_unique_local() || is_tailscale_ipv6(local))
        && (remote.is_unique_local() || is_tailscale_ipv6(remote))
}

pub(crate) fn invitation_addresses(bind: IpAddr) -> Vec<Ipv4Addr> {
    let mut addresses: Vec<_> = private_ipv4_interfaces()
        .into_iter()
        .map(|(address, _)| address)
        .chain(tailscale_ipv4_interfaces())
        .filter(|&address| bind.is_unspecified() || bind == IpAddr::V4(address))
        .collect();
    addresses.sort_unstable();
    addresses.dedup();
    addresses
}

fn is_tailscale_ipv4(address: Ipv4Addr) -> bool {
    let [a, b, ..] = address.octets();
    a == 100 && (64..=127).contains(&b)
}

fn is_tailscale_ipv6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    segments[0] == 0xfd7a && segments[1] == 0x115c && segments[2] == 0xa1e0
}

fn local_ipv4_interfaces() -> Vec<Ipv4Addr> {
    let Some(list) = InterfaceList::open() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|interface| {
            let flags = interface.ifa_flags;
            if flags & libc::IFF_UP as u32 == 0 || flags & libc::IFF_LOOPBACK as u32 != 0 {
                return None;
            }
            let address = unsafe { ipv4_address(interface.ifa_addr) }?;
            is_local_ipv4(address).then_some(address)
        })
        .collect()
}

fn local_ipv6_interface(interface: &libc::ifaddrs) -> Option<(Ipv6Addr, u128, u32)> {
    let flags = interface.ifa_flags;
    if flags & libc::IFF_UP as u32 == 0
        || flags & libc::IFF_LOOPBACK as u32 != 0
        || interface.ifa_name.is_null()
    {
        return None;
    }
    let index = unsafe { libc::if_nametoindex(interface.ifa_name) };
    let mut address = unsafe { ipv6_bytes(interface.ifa_addr, false) }?;
    let mask = u128::from_be_bytes(unsafe { ipv6_bytes(interface.ifa_netmask, true) }?);
    if Ipv6Addr::from(address).is_unicast_link_local()
        && u16::from_be_bytes([address[2], address[3]]) as u32 == index
    {
        address[2..4].fill(0);
    }
    (index != 0).then_some((Ipv6Addr::from(address), mask, index))
}

fn tailscale_ipv4_interfaces() -> Vec<Ipv4Addr> {
    let Some(list) = InterfaceList::open() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|interface| {
            let flags = interface.ifa_flags;
            if flags & libc::IFF_UP as u32 == 0 || flags & libc::IFF_LOOPBACK as u32 != 0 {
                return None;
            }
            let address = unsafe { ipv4_address(interface.ifa_addr) }?;
            is_tailscale_ipv4(address).then_some(address)
        })
        .collect()
}

fn private_ipv4_interfaces() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    let Some(list) = InterfaceList::open() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(private_ipv4_interface)
        .filter(|&(address, mask)| same_subnet(address, address, mask))
        .collect()
}

fn private_ipv4_interface(interface: &libc::ifaddrs) -> Option<(Ipv4Addr, Ipv4Addr)> {
    let flags = interface.ifa_flags;
    if flags & libc::IFF_UP as u32 == 0
        || flags & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) as u32 != 0
    {
        return None;
    }
    let address = unsafe { ipv4_address(interface.ifa_addr) }?;
    let mask = unsafe { ipv4_netmask(interface.ifa_netmask) }?;
    address.is_private().then_some((address, mask))
}

fn private_ipv6(address: Ipv6Addr) -> bool {
    address.is_unique_local() || address.is_unicast_link_local()
}

fn ipv6_interface(interface: &libc::ifaddrs) -> Option<(Ipv6Addr, u128, u32)> {
    let flags = interface.ifa_flags;
    if flags & libc::IFF_UP as u32 == 0
        || flags & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) as u32 != 0
        || interface.ifa_name.is_null()
    {
        return None;
    }
    // Darwin can trim the trailing zero bytes of an IPv6 netmask.
    let index = unsafe { libc::if_nametoindex(interface.ifa_name) };
    let mut address = unsafe { ipv6_bytes(interface.ifa_addr, false) }?;
    let mask = u128::from_be_bytes(unsafe { ipv6_bytes(interface.ifa_netmask, true) }?);
    if Ipv6Addr::from(address).is_unicast_link_local()
        && u16::from_be_bytes([address[2], address[3]]) as u32 == index
    {
        address[2..4].fill(0);
    }
    (index != 0).then_some((Ipv6Addr::from(address), mask, index))
}

/// Only advertise the address of the physical route used by the paired LAN peer.
pub(crate) fn wake_mac(local: HostAddress, remote: HostAddress) -> Option<String> {
    let list = InterfaceList::open()?;
    let matched = match (local.with_port(0), remote.with_port(0)) {
        (SocketAddr::V4(local), SocketAddr::V4(remote)) => {
            let (local, remote) = (*local.ip(), *remote.ip());
            if !local.is_private() || !remote.is_private() {
                return None;
            }
            list.iter().find(|interface| {
                private_ipv4_interface(interface).is_some_and(|(address, mask)| {
                    address == local && same_subnet(address, remote, mask)
                })
            })
        }
        (SocketAddr::V6(local), SocketAddr::V6(remote)) => {
            if !private_ipv6(*local.ip()) || !private_ipv6(*remote.ip()) {
                return None;
            }
            list.iter().find(|interface| {
                ipv6_interface(interface).is_some_and(|(address, mask, index)| {
                    address == *local.ip()
                        && (!address.is_unicast_link_local()
                            || (local.scope_id() == index && remote.scope_id() == index))
                        && same_ipv6_subnet(address, *remote.ip(), mask)
                })
            })
        }
        _ => return None,
    }?;
    if matched.ifa_name.is_null() {
        return None;
    }
    let name = unsafe { CStr::from_ptr(matched.ifa_name) };
    link_mac_for_interface(&list, name)
}

/// Returns the hardware MAC address of the active primary LAN interface (preferring `en0`,
/// then any active `en*` interface with a private IPv4, then any active `en*` interface).
pub(crate) fn primary_wake_mac() -> Option<String> {
    let list = InterfaceList::open()?;
    let mut best: Option<(u8, String)> = None;

    for interface in list.iter() {
        if interface.ifa_name.is_null() {
            continue;
        }
        let flags = interface.ifa_flags as i32;
        if (flags & libc::IFF_UP) == 0
            || (flags & libc::IFF_RUNNING) == 0
            || (flags & libc::IFF_LOOPBACK) != 0
        {
            continue;
        }
        let cname = unsafe { CStr::from_ptr(interface.ifa_name) };
        let Ok(name) = cname.to_str() else {
            continue;
        };
        let has_private_v4 = private_ipv4_interface(interface).is_some();
        let priority = if name == "en0" && has_private_v4 {
            0
        } else if name.starts_with("en") && has_private_v4 {
            1
        } else if has_private_v4 {
            2
        } else if name == "en0" {
            3
        } else if name.starts_with("en") {
            4
        } else {
            continue;
        };
        if best.as_ref().is_some_and(|(p, _)| *p <= priority) {
            continue;
        }
        if let Some(mac) = link_mac_for_interface(&list, cname) {
            best = Some((priority, mac));
            if priority == 0 {
                break;
            }
        }
    }

    best.map(|(_, mac)| mac)
}

fn link_mac_for_interface(list: &InterfaceList, name: &CStr) -> Option<String> {
    list.iter().find_map(|link| {
        if link.ifa_name.is_null() || unsafe { CStr::from_ptr(link.ifa_name) } != name {
            return None;
        }
        if link.ifa_addr.is_null() {
            return None;
        }
        // getifaddrs owns each Darwin sockaddr for the lifetime of this list.
        let addr = link.ifa_addr.cast::<u8>();
        let length = usize::from(unsafe { *addr.as_ref()? });
        let bytes = unsafe { std::slice::from_raw_parts(addr, length) };
        let mac = wake_link_address(bytes)?;
        let [a, b, c, d, e, f] = mac;
        Some(format!("{a:02X}:{b:02X}:{c:02X}:{d:02X}:{e:02X}:{f:02X}"))
    })
}

fn wake_link_address(bytes: &[u8]) -> Option<[u8; 6]> {
    // Darwin sockaddr_dl begins with length/family, a 2-byte index, then
    // type/name length/address length/selector length and variable data.
    const ETHERNET: u8 = 0x06;
    const IEEE_80211: u8 = 0x47;
    let [len, family, _, _, kind, name_len, address_len, _, ..] = *bytes else {
        return None;
    };
    if i32::from(family) != libc::AF_LINK
        || !matches!(kind, ETHERNET | IEEE_80211)
        || address_len != 6
        || usize::from(len) != bytes.len()
    {
        return None;
    }
    let start = 8 + usize::from(name_len);
    let mac: [u8; 6] = bytes.get(start..start + 6)?.try_into().ok()?;
    (mac[0] & 1 == 0 && mac != [0; 6]).then_some(mac)
}

struct InterfaceList(*mut libc::ifaddrs);

impl InterfaceList {
    fn open() -> Option<Self> {
        let mut list = ptr::null_mut();
        (unsafe { libc::getifaddrs(&mut list) } == 0).then_some(Self(list))
    }

    fn iter(&self) -> impl Iterator<Item = &libc::ifaddrs> {
        // The linked list remains live until this owner drops it.
        unsafe { std::iter::successors(self.0.as_ref(), |node| node.ifa_next.as_ref()) }
    }
}

impl Drop for InterfaceList {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { libc::freeifaddrs(self.0) };
        }
    }
}

unsafe fn ipv4_address(address: *const libc::sockaddr) -> Option<Ipv4Addr> {
    let bytes = address.cast::<u8>();
    if bytes.is_null()
        || usize::from(bytes.read()) < std::mem::size_of::<libc::sockaddr_in>()
        || i32::from(bytes.add(1).read()) != libc::AF_INET
    {
        return None;
    }
    let socket = std::ptr::read_unaligned(address.cast::<libc::sockaddr_in>());
    Some(Ipv4Addr::from(socket.sin_addr.s_addr.to_ne_bytes()))
}

unsafe fn ipv4_netmask(address: *const libc::sockaddr) -> Option<Ipv4Addr> {
    let bytes = address.cast::<u8>();
    if bytes.is_null() {
        return None;
    }
    let length = usize::from(bytes.read());
    let offset = std::mem::offset_of!(libc::sockaddr_in, sin_addr);
    if length <= offset {
        return None;
    }
    let family = i32::from(bytes.add(1).read());
    if family != libc::AF_INET && family != libc::AF_UNSPEC {
        return None;
    }
    // Darwin trims trailing zero bytes from the sockaddr used for netmasks.
    let count = (length - offset).min(4);
    let mut mask = [0; 4];
    mask[..count].copy_from_slice(std::slice::from_raw_parts(bytes.add(offset), count));
    Some(Ipv4Addr::from(mask))
}

unsafe fn ipv6_bytes(address: *const libc::sockaddr, netmask: bool) -> Option<[u8; 16]> {
    let bytes = address.cast::<u8>();
    if bytes.is_null() {
        return None;
    }
    let length = usize::from(bytes.read());
    let offset = std::mem::offset_of!(libc::sockaddr_in6, sin6_addr);
    if length <= offset || (!netmask && length < offset + 16) {
        return None;
    }
    let family = i32::from(bytes.add(1).read());
    if family != libc::AF_INET6 && !(netmask && family == libc::AF_UNSPEC) {
        return None;
    }
    let count = (length - offset).min(16);
    let mut value = [0; 16];
    value[..count].copy_from_slice(std::slice::from_raw_parts(bytes.add(offset), count));
    Some(value)
}

fn same_ipv6_subnet(local: Ipv6Addr, remote: Ipv6Addr, mask: u128) -> bool {
    let host_bits = !mask;
    mask != 0
        && host_bits & host_bits.wrapping_add(1) == 0
        && (u128::from(local) & mask) == (u128::from(remote) & mask)
}

fn same_subnet(local: Ipv4Addr, remote: Ipv4Addr, mask: Ipv4Addr) -> bool {
    let mask = u32::from(mask);
    let host_bits = !mask;
    mask != 0
        && host_bits & host_bits.wrapping_add(1) == 0
        && (u32::from(local) & mask) == (u32::from(remote) & mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observed_route_requires_loopback_pair_or_matching_interface() {
        let ip = |value: &str| value.parse().unwrap();
        assert!(local_route(ip("127.0.0.1"), ip("127.0.0.2")));
        assert!(!local_route(ip("127.0.0.1"), ip("10.0.0.2")));
        assert!(!local_route(ip("192.168.0.1"), ip("198.51.100.4")));
        let local = Ipv4Addr::new(10, 17, 18, 1);
        let mask = Ipv4Addr::new(255, 255, 255, 0);
        assert!(same_subnet(local, Ipv4Addr::new(10, 17, 18, 35), mask));
        assert!(!same_subnet(local, Ipv4Addr::new(10, 17, 19, 35), mask));
        assert!(!same_subnet(
            local,
            Ipv4Addr::new(10, 17, 18, 35),
            Ipv4Addr::UNSPECIFIED
        ));
        assert!(is_local_ipv4(Ipv4Addr::new(192, 168, 1, 10)));
        assert!(is_local_ipv4(Ipv4Addr::new(169, 254, 10, 2)));
        assert!(is_local_ipv4(Ipv4Addr::new(100, 64, 0, 5)));
        assert!(!is_local_ipv4(Ipv4Addr::new(198, 51, 100, 4)));
    }

    #[test]
    fn ipv6_route_allows_same_lan_prefix_and_private_ula_but_rejects_unrelated_global() {
        let mask = u128::from(u64::MAX) << 64;
        let lan_global_a: Ipv6Addr = "240e:3b0:1234:5600::1".parse().unwrap();
        let lan_global_b: Ipv6Addr = "240e:3b0:1234:5600::2".parse().unwrap();
        let wan_global: Ipv6Addr = "240e:3b0:9999:1100::2".parse().unwrap();
        assert!(ipv6_route_allowed(lan_global_a, 0, lan_global_b, 0, mask, 4));
        assert!(!ipv6_route_allowed(lan_global_a, 0, wan_global, 0, mask, 4));

        let ula_a: Ipv6Addr = "fd12:3456:789a:1::1".parse().unwrap();
        let ula_b: Ipv6Addr = "fd12:3456:789a:2::2".parse().unwrap();
        assert!(ipv6_route_allowed(ula_a, 0, ula_b, 0, mask, 4));
        assert!(!ipv6_route_allowed(ula_a, 0, wan_global, 0, mask, 4));

        let ll_a: Ipv6Addr = "fe80::1".parse().unwrap();
        let ll_b: Ipv6Addr = "fe80::2".parse().unwrap();
        assert!(ipv6_route_allowed(ll_a, 4, ll_b, 4, mask, 4));
        assert!(!ipv6_route_allowed(ll_a, 4, ll_b, 5, mask, 4));
    }

    #[test]
    fn ipv6_private_routes_require_matching_network_and_preserve_loopback_families() {
        let host = |value: &str| value.parse().unwrap();
        assert!(local_route(host("::1"), host("::1")));
        assert!(local_route(host("::ffff:127.0.0.1"), host("127.0.0.1")));
        assert!(!local_route(host("::1"), host("127.0.0.1")));
        assert!(!local_route(host("::1"), host("fe80::1%2")));
        assert!(private_ipv6("fe80::1".parse().unwrap()));
        assert!(private_ipv6("fd12::1".parse().unwrap()));
        assert!(!private_ipv6("2001:db8::1".parse().unwrap()));
        let mask = u128::from(u64::MAX) << 64;
        let local = "fd12:3456:789a:1::1".parse().unwrap();
        let same_link = "fd12:3456:789a:1::2".parse().unwrap();
        let other_link = "fd12:3456:789a:2::2".parse().unwrap();
        assert!(same_ipv6_subnet(local, same_link, mask));
        assert!(!same_ipv6_subnet(local, other_link, mask));
        assert!(!same_ipv6_subnet(local, same_link, 0));
        assert!(!same_ipv6_subnet(local, same_link, mask | 1));
        let bytes = [
            16,
            libc::AF_INET6 as u8,
            0,
            0,
            0,
            0,
            0,
            0,
            255,
            255,
            255,
            255,
            255,
            255,
            255,
            255,
        ];
        assert_eq!(
            unsafe { ipv6_bytes(bytes.as_ptr().cast(), true) }.map(u128::from_be_bytes),
            Some(mask)
        );
    }

    #[test]
    fn darwin_truncated_netmask_uses_implicit_zero_bytes() {
        let mask = [7u8, libc::AF_INET as u8, 0, 0, 255, 255, 255];
        let decoded = unsafe { ipv4_netmask(mask.as_ptr().cast()) };
        assert_eq!(decoded, Some(Ipv4Addr::new(255, 255, 255, 0)));
        let zero = [4u8, libc::AF_INET as u8, 0, 0];
        assert_eq!(unsafe { ipv4_netmask(zero.as_ptr().cast()) }, None);
    }

    #[test]
    fn wake_mac_uses_only_valid_unicast_link_addresses() {
        let mut link = [
            17,
            libc::AF_LINK as u8,
            0,
            0,
            0x06,
            3,
            6,
            0,
            b'e',
            b'n',
            b'0',
            2,
            0,
            0,
            0,
            0,
            1,
        ];
        assert_eq!(wake_link_address(&link), Some([2, 0, 0, 0, 0, 1]));
        link[4] = 0x47;
        assert_eq!(wake_link_address(&link), Some([2, 0, 0, 0, 0, 1]));
        assert_eq!(wake_link_address(&link[..16]), None);
        link[5] = 200;
        assert_eq!(wake_link_address(&link), None);
        link[5] = 3;
        link[11] = 0xff;
        assert_eq!(wake_link_address(&link), None);
        let ip = "127.0.0.1".parse().unwrap();
        assert_eq!(wake_mac(ip, ip), None);
    }
}
