use crate::identity::{certificate, Identity};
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
    net::{IpAddr, Ipv4Addr},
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

pub(crate) fn local_route(local: IpAddr, remote: IpAddr) -> bool {
    let (IpAddr::V4(local), IpAddr::V4(remote)) = (local, remote) else {
        return false;
    };
    if local.is_loopback() && remote.is_loopback() {
        return true;
    }
    if !local.is_private() || !remote.is_private() {
        return false;
    }
    private_ipv4_interfaces()
        .into_iter()
        .any(|(address, mask)| address == local && same_subnet(local, remote, mask))
}

pub(crate) fn invitation_addresses(bind: Ipv4Addr) -> Vec<Ipv4Addr> {
    let mut addresses: Vec<_> = private_ipv4_interfaces()
        .into_iter()
        .map(|(address, _)| address)
        .filter(|&address| bind.is_unspecified() || bind == address)
        .collect();
    addresses.sort_unstable();
    addresses.dedup();
    addresses
}

fn private_ipv4_interfaces() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    let mut address_list = ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut address_list) } != 0 {
        return Vec::new();
    }
    let list = InterfaceList(address_list);
    let mut networks = Vec::new();
    let mut current = list.0;
    while let Some(interface) = unsafe { current.as_ref() } {
        let is_up = interface.ifa_flags & libc::IFF_UP as u32 != 0;
        let is_local_network = interface.ifa_flags & libc::IFF_LOOPBACK as u32 == 0
            && interface.ifa_flags & libc::IFF_POINTOPOINT as u32 == 0;
        if is_up && is_local_network {
            let address = unsafe { ipv4_address(interface.ifa_addr) };
            let mask = unsafe { ipv4_netmask(interface.ifa_netmask) };
            if let (Some(address), Some(mask)) = (address, mask) {
                if address.is_private() && same_subnet(address, address, mask) {
                    networks.push((address, mask));
                }
            }
        }
        current = interface.ifa_next;
    }
    networks
}

struct InterfaceList(*mut libc::ifaddrs);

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
    let socket = &*address.cast::<libc::sockaddr_in>();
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
    }

    #[test]
    fn darwin_truncated_netmask_uses_implicit_zero_bytes() {
        let mask = [7u8, libc::AF_INET as u8, 0, 0, 255, 255, 255];
        let decoded = unsafe { ipv4_netmask(mask.as_ptr().cast()) };
        assert_eq!(decoded, Some(Ipv4Addr::new(255, 255, 255, 0)));
        let zero = [4u8, libc::AF_INET as u8, 0, 0];
        assert_eq!(unsafe { ipv4_netmask(zero.as_ptr().cast()) }, None);
    }
}
