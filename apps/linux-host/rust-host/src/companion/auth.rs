use super::CompanionServerConfig;
use crate::direct_invite::is_clash_fake_ipv4;
use crate::host_state::{compute_cert_sha256_fingerprint, compute_spki_sha256_fingerprint};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

pub(super) fn canonical_peer_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}

/// Returns `true` if `peer` is loopback, RFC 1918 private, link-local, CGNAT/Tailscale,
/// or IPv6 ULA/link-local.
pub fn is_local(peer: SocketAddr) -> bool {
    match peer.ip() {
        IpAddr::V4(v4) => is_local_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                is_local_v4(v4)
            } else {
                v6.is_loopback()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        }
    }
}

fn is_local_v4(v4: Ipv4Addr) -> bool {
    if is_clash_fake_ipv4(v4) {
        return false;
    }
    let octets = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
}

pub fn is_paired_or_dev_loopback(
    peer: SocketAddr,
    authenticated_tls: bool,
    snapshot: &CompanionServerConfig,
) -> bool {
    authenticated_tls || (snapshot.allow_insecure_loopback && peer.ip().is_loopback())
}

/// Authorizes an HTTP route given the peer address, TLS authentication state, and config.
pub fn authorize_http_route(
    peer: SocketAddr,
    authenticated_tls: bool,
    method: &str,
    path: &str,
    snapshot: &CompanionServerConfig,
) -> std::result::Result<(), (u16, &'static str, &'static str)> {
    authorize_http_route_with_transport(peer, false, authenticated_tls, method, path, snapshot)
}

pub(super) fn authorize_http_route_with_transport(
    peer: SocketAddr,
    is_tls: bool,
    authenticated_tls: bool,
    method: &str,
    path: &str,
    snapshot: &CompanionServerConfig,
) -> std::result::Result<(), (u16, &'static str, &'static str)> {
    if path.starts_with("/v1/terminal") {
        return if authenticated_tls || (!is_tls && is_paired_or_dev_loopback(peer, false, snapshot)) {
            Ok(())
        } else {
            Err((403, "Forbidden", "paired_tls_required"))
        };
    }
    match (method, path) {
        ("GET", "/v1/ssh") => {
            if authenticated_tls || (!is_tls && is_local(peer)) {
                Ok(())
            } else {
                Err((403, "Forbidden", "paired_tls_required"))
            }
        }
        ("GET", "/v1/approvals/pending") | ("POST", "/v1/approvals/decide") => {
            if !is_tls && canonical_peer_ip(peer.ip()).is_loopback() {
                Ok(())
            } else {
                Err((403, "Forbidden", "loopback_only"))
            }
        }
        ("GET", "/v1/displays")
        | ("POST", "/v1/displays/select")
        | ("POST", "/v1/displays/lease")
        | ("POST", "/v1/displays/session")
        | ("POST", "/v1/displays/input-status")
        | ("GET", "/v1/displays/microphone")
        | ("POST", "/v1/displays/microphone")
        | ("GET", "/v1/displays/clipboard")
        | ("POST", "/v1/displays/clipboard")
        | ("GET", "/v1/microphone")
        | ("POST", "/v1/transfer/pair")
        | ("GET", "/v1/transfer/roots")
        | ("POST", "/v1/transfer/list")
        | ("POST", "/v1/transfer/download")
        | ("GET", "/v1/lock-state")
        | ("POST", "/piulink/auto-unlock")
        | ("POST", "/v1/ssh/authorize")
        | ("POST", "/v1/diagnostics/upload") => {
            if authenticated_tls || (!is_tls && is_paired_or_dev_loopback(peer, false, snapshot)) {
                Ok(())
            } else {
                Err((403, "Forbidden", "paired_tls_required"))
            }
        }
        _ => Ok(()),
    }
}

pub(super) fn match_paired_client_cert(
    cert_der: &[u8],
    paired_fingerprints: &[String],
) -> Option<String> {
    let cert_fp = compute_cert_sha256_fingerprint(cert_der);
    let spki_fp = compute_spki_sha256_fingerprint(cert_der).ok();
    paired_fingerprints
        .iter()
        .find(|fp| {
            fp.eq_ignore_ascii_case(&cert_fp)
                || spki_fp
                    .as_deref()
                    .map(|spki| fp.eq_ignore_ascii_case(spki))
                    .unwrap_or(false)
        })
        .map(|fp| fp.to_ascii_uppercase())
}
