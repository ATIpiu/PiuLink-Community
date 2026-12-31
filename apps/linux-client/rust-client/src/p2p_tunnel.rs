//! Pure-Rust P2P Direct Invite Tunnel client for Linux,
//! wire-aligned with Windows Client (`apps/windows-client/rust-client/src/invite.rs`)
//! and `piulink-tunnel` (ICE / QUIC / RawUDP).

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}, Engine as _};
use piulink_tunnel::{
    Config, InputConfig, Lease, Role, TransportPreference, TunnelSession, DESKTOP_FILE_RECEIVE_PORT,
};
use rand::{rngs::OsRng, RngCore};
use rsa::{
    pkcs1::DecodeRsaPrivateKey,
    pkcs8::{DecodePrivateKey, DecodePublicKey},
    traits::PublicKeyParts,
    Oaep, Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use x509_parser::parse_x509_certificate;
use zeroize::Zeroizing;

use crate::gamestream::ClientIdentity;
use crate::invite::{
    build_candidate_servers, default_rendezvous_servers, is_clash_fake_ip, ParsedHostInvite,
};

const DIRECTORY_TIMEOUT: Duration = Duration::from_secs(8);
const DIRECTORY_LIMIT: u64 = 4096;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PeerInfo {
    cert: String,
    public_direct: Option<String>,
}

#[derive(Serialize)]
struct Offer<'a> {
    id: &'a str,
    time: i64,
    wrapped: String,
    cert: String,
    signature: String,
}

#[derive(Deserialize)]
struct Opened {
    ticket: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedPresence {
    pub host_id: String,
    #[serde(default)]
    pub addresses: Vec<String>,
}

pub struct P2pTunnelHandle {
    pub local_address: Ipv4Addr,
    pub host_id: String,
    pub lease_id: String,
    pub service_base: String,
    pub session: TunnelSession,
}

fn parse_http_month(name: &str) -> Option<i64> {
    if name.eq_ignore_ascii_case("Jan") {
        Some(1)
    } else if name.eq_ignore_ascii_case("Feb") {
        Some(2)
    } else if name.eq_ignore_ascii_case("Mar") {
        Some(3)
    } else if name.eq_ignore_ascii_case("Apr") {
        Some(4)
    } else if name.eq_ignore_ascii_case("May") {
        Some(5)
    } else if name.eq_ignore_ascii_case("Jun") {
        Some(6)
    } else if name.eq_ignore_ascii_case("Jul") {
        Some(7)
    } else if name.eq_ignore_ascii_case("Aug") {
        Some(8)
    } else if name.eq_ignore_ascii_case("Sep") {
        Some(9)
    } else if name.eq_ignore_ascii_case("Oct") {
        Some(10)
    } else if name.eq_ignore_ascii_case("Nov") {
        Some(11)
    } else if name.eq_ignore_ascii_case("Dec") {
        Some(12)
    } else {
        None
    }
}

fn days_in_http_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 0,
    }
}

fn parse_http_date_unix(value: &str) -> Option<i64> {
    let parts: Vec<&str> = value.trim().split_whitespace().collect();
    let (day, month, year, hms_str) = match parts.as_slice() {
        [wkday, d, m, y, hms, tz] if wkday.ends_with(',') && tz.eq_ignore_ascii_case("GMT") => {
            (d.parse::<i64>().ok()?, parse_http_month(m)?, y.parse::<i64>().ok()?, *hms)
        }
        [wkday, dmy, hms, tz] if wkday.ends_with(',') && tz.eq_ignore_ascii_case("GMT") => {
            let mut segs = dmy.split('-');
            let d: i64 = segs.next()?.parse().ok()?;
            let m = parse_http_month(segs.next()?)?;
            let y_raw = segs.next()?;
            if segs.next().is_some() {
                return None;
            }
            let y: i64 = if y_raw.len() == 2 {
                let yy: i64 = y_raw.parse().ok()?;
                if yy < 70 { 2000 + yy } else { 1900 + yy }
            } else {
                y_raw.parse().ok()?
            };
            (d, m, y, *hms)
        }
        [wkday, m, d, hms, y] if !wkday.ends_with(',') => {
            (d.parse::<i64>().ok()?, parse_http_month(m)?, y.parse::<i64>().ok()?, *hms)
        }
        _ => return None,
    };
    let mut hms = hms_str.split(':');
    let hour: i64 = hms.next()?.parse().ok()?;
    let min: i64 = hms.next()?.parse().ok()?;
    let sec: i64 = hms.next()?.parse().ok()?;
    if hms.next().is_some()
        || !(1970..=9999).contains(&year)
        || !(1..=days_in_http_month(year, month)).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&min)
        || !(0..=60).contains(&sec)
    {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3_600 + min * 60 + sec)
}

fn anchored_offer_timestamp(server_clock: Option<(i64, Instant)>) -> Result<i64> {
    if let Some((unix_sec, captured)) = server_clock {
        return Ok(unix_sec.saturating_add(captured.elapsed().as_secs() as i64));
    }
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| anyhow!("invalid system clock"))?
        .as_secs() as i64)
}

fn is_usable_resolved_ip(ip: IpAddr) -> bool {
    if is_clash_fake_ip(ip) {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => {
            !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_multicast()
                && !v4.is_unspecified()
                && !v4.is_broadcast()
                && v4.octets()[0] != 0
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_usable_resolved_ip(IpAddr::V4(v4));
            }
            if v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() {
                return false;
            }
            // Reject IPv6 link-local fe80::/10.
            (v6.segments()[0] & 0xffc0) != 0xfe80
        }
    }
}

struct RendezvousCallError {
    status: Option<u16>,
    server_clock: Option<(i64, Instant)>,
    message: String,
}

fn post_rendezvous_at<T: DeserializeOwned>(
    service_base: &str,
    room: &str,
    api_version: &str,
    action: &str,
    body: Option<&Offer<'_>>,
) -> std::result::Result<(T, Option<(i64, Instant)>), RendezvousCallError> {
    let client: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(DIRECTORY_TIMEOUT))
        .proxy(None)
        .build()
        .into();
    let header_val = Zeroizing::new(format!("Bearer {room}"));
    let mut header = ureq::http::HeaderValue::from_str(&header_val).map_err(|_| {
        RendezvousCallError {
            status: None,
            server_clock: None,
            message: "invalid invite room bearer token".into(),
        }
    })?;
    header.set_sensitive(true);
    let url = format!("{service_base}{api_version}/{action}");
    let req = client.post(&url).header("Authorization", header);
    let response = if let Some(b) = body {
        req.send_json(b)
    } else {
        req.send_empty()
    };
    let (reply, server_clock) = match response {
        Ok(r) => {
            let captured_clock = r
                .headers()
                .get("Date")
                .and_then(|v| v.to_str().ok())
                .and_then(parse_http_date_unix)
                .map(|unix| (unix, Instant::now()));
            let code = r.status().as_u16();
            if r.status().is_success() {
                (r, captured_clock)
            } else {
                let message = if code == 403 {
                    "host public direct access is disabled (403)".into()
                } else if code == 404 {
                    "invite is closed, expired, or host offline (404)".into()
                } else {
                    format!("rendezvous {api_version}/{action} failed with HTTP {code}")
                };
                return Err(RendezvousCallError {
                    status: Some(code),
                    server_clock: captured_clock,
                    message,
                });
            }
        }
        Err(err) => {
            return Err(RendezvousCallError {
                status: None,
                server_clock: None,
                message: format!("rendezvous {api_version}/{action} request failed: {err}"),
            });
        }
    };
    let parsed = reply
        .into_body()
        .into_with_config()
        .limit(DIRECTORY_LIMIT)
        .read_json()
        .map_err(|e| RendezvousCallError {
            status: Some(200),
            server_clock,
            message: format!("invalid JSON from rendezvous {api_version}/{action}: {e}"),
        })?;
    Ok((parsed, server_clock))
}

fn validate_peer_cert(cert_b64: &str, host_key: Option<&str>) -> Result<RsaPublicKey> {
    let der = STANDARD
        .decode(cert_b64.trim())
        .map_err(|_| anyhow!("invalid base64 host cert from rendezvous"))?;
    let (rest, cert) = parse_x509_certificate(&der)
        .map_err(|_| anyhow!("invalid X.509 host cert from rendezvous"))?;
    if !rest.is_empty() {
        bail!("trailing bytes in host certificate");
    }
    let spki = cert.public_key().raw;
    let digest = Sha256::digest(spki);
    if let Some(expected) = host_key {
        let actual = format!("{digest:X}");
        if !bool::from(actual.as_bytes().ct_eq(expected.as_bytes())) {
            bail!("rendezvous host cert SPKI mismatch against invite hostKey");
        }
    }
    let key = RsaPublicKey::from_public_key_der(spki)
        .map_err(|_| anyhow!("host cert public key is not valid RSA SPKI"))?;
    if !(2048..=4096).contains(&key.n().bits()) {
        bail!("unsupported host RSA key size: {}", key.n().bits());
    }
    Ok(key)
}

fn create_offer<'a>(
    room: &str,
    id: &'a str,
    time: i64,
    peer_key: &RsaPublicKey,
    identity: &ClientIdentity,
    secret: &[u8; 32],
) -> Result<Offer<'a>> {
    let cert = rustls_pemfile::certs(&mut identity.cert_pem.as_slice())
        .next()
        .ok_or_else(|| anyhow!("client cert PEM empty"))?
        .map_err(|_| anyhow!("parse client cert PEM failed"))?;
    let key = rustls_pemfile::private_key(&mut identity.key_pem.as_slice())
        .map_err(|_| anyhow!("parse client key PEM failed"))?
        .ok_or_else(|| anyhow!("no client private key found"))?;
    let rsa_key = match key {
        rustls::pki_types::PrivateKeyDer::Pkcs1(k) => {
            RsaPrivateKey::from_pkcs1_der(k.secret_pkcs1_der())
                .map_err(|_| anyhow!("invalid PKCS#1 RSA client key"))?
        }
        rustls::pki_types::PrivateKeyDer::Pkcs8(k) => {
            RsaPrivateKey::from_pkcs8_der(k.secret_pkcs8_der())
                .map_err(|_| anyhow!("invalid PKCS#8 RSA client key"))?
        }
        _ => bail!("client identity key must be RSA for P2P offer signing"),
    };

    let wrapped = peer_key
        .encrypt(&mut OsRng, Oaep::new::<Sha256>(), secret)
        .map_err(|_| anyhow!("RSA-OAEP wrap of P2P session secret failed"))?;
    let wrapped_b64 = STANDARD.encode(wrapped);
    let transcript = Zeroizing::new(format!("piulink-punch-v2\n{room}\n{id}\n{time}\n{wrapped_b64}"));
    let sig = rsa_key
        .sign(
            Pkcs1v15Sign::new::<Sha256>(),
            &Sha256::digest(transcript.as_bytes()),
        )
        .map_err(|_| anyhow!("RSA sign of P2P offer failed"))?;
    Ok(Offer {
        id,
        time,
        wrapped: wrapped_b64,
        cert: STANDARD.encode(cert),
        signature: STANDARD.encode(sig),
    })
}

fn loopback_for_host(host_id: &str) -> Ipv4Addr {
    let tag = Sha256::digest(host_id.as_bytes());
    Ipv4Addr::new(127, 1 + tag[0] % 254, tag[1], 1 + tag[2] % 254)
}

struct OpenedP2pLease {
    service_base: String,
    lease_id: String,
    ticket: Zeroizing<String>,
    secret: Zeroizing<[u8; 32]>,
}

/// Races `POST {server}v1/resolve` concurrently across `[invite.service_base] + configured_servers`
/// (deduplicated). The first server returning a valid matching host presence wins immediately.
pub fn resolve_presence_concurrent(
    invite: &ParsedHostInvite,
    configured_servers: &[String],
) -> Result<(String, ResolvedPresence)> {
    let candidates = build_candidate_servers(&invite.service_base, configured_servers);
    let (tx, rx) = mpsc::channel::<Result<(String, ResolvedPresence)>>();
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut spawned = 0usize;
    let mut spawn_errors = Vec::new();

    for server in candidates {
        let tx = tx.clone();
        let cancel = Arc::clone(&cancelled);
        let room = invite.room.clone();
        let expected_host_id = invite.host_id.clone();
        match thread::Builder::new()
            .name("piulink-v1-resolve".to_string())
            .spawn(move || {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let res = (|| -> Result<(String, ResolvedPresence)> {
                    let (mut presence, _): (ResolvedPresence, _) =
                        post_rendezvous_at(&server, &room, "v1", "resolve", None)
                            .map_err(|e| anyhow!(e.message))?;
                    if cancel.load(Ordering::Acquire) {
                        bail!("cancelled after peer won");
                    }
                    if !presence.host_id.eq_ignore_ascii_case(&expected_host_id) {
                        bail!("rendezvous v1/resolve hostId mismatch from {server}");
                    }
                    presence.addresses.retain(|addr| {
                        addr.parse::<IpAddr>()
                            .map(is_usable_resolved_ip)
                            .unwrap_or(false)
                    });
                    if presence.addresses.is_empty() {
                        bail!("rendezvous v1/resolve returned no valid addresses from {server}");
                    }
                    Ok((server.clone(), presence))
                })();
                if !cancel.load(Ordering::Acquire) {
                    let _ = tx.send(res);
                }
            }) {
            Ok(_) => spawned += 1,
            Err(err) => spawn_errors.push(format!("failed to spawn resolve probe: {err}")),
        }
    }
    drop(tx);

    let mut errors = spawn_errors;
    for _ in 0..spawned {
        match rx.recv() {
            Ok(Ok(winner)) => {
                cancelled.store(true, Ordering::Release);
                return Ok(winner);
            }
            Ok(Err(err)) => errors.push(err.to_string()),
            Err(_) => break,
        }
    }
    let ordered = prioritize_rendezvous_errors(errors);
    bail!(
        "all rendezvous servers failed v1/resolve: {}",
        ordered.join("; ")
    )
}

/// Races read-only `POST v2/identity` concurrently across `candidates`, returning the first
/// responding server and its isolated HTTP `Date` clock anchor immediately so slow/dead
/// servers neither block negotiation nor overwrite the winning server's clock anchor.
fn race_identity(
    candidates: &[String],
    room: &str,
) -> Result<(String, PeerInfo, Option<(i64, Instant)>)> {
    let (tx, rx) =
        mpsc::channel::<Result<(String, PeerInfo, Option<(i64, Instant)>)>>();
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut spawned = 0usize;
    let mut spawn_errors = Vec::new();

    for server in candidates {
        let tx = tx.clone();
        let cancel = Arc::clone(&cancelled);
        let server = server.clone();
        let room = room.to_string();
        match thread::Builder::new()
            .name("piulink-v2-identity".to_string())
            .spawn(move || {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let res = post_rendezvous_at::<PeerInfo>(&server, &room, "v2", "identity", None)
                    .map(|(peer, clock)| (server, peer, clock))
                    .map_err(|e| anyhow!(e.message));
                if !cancel.load(Ordering::Acquire) {
                    let _ = tx.send(res);
                }
            }) {
            Ok(_) => spawned += 1,
            Err(err) => spawn_errors.push(format!("failed to spawn identity probe: {err}")),
        }
    }
    drop(tx);

    let mut errors = spawn_errors;
    for _ in 0..spawned {
        match rx.recv() {
            Ok(Ok(winner)) => {
                cancelled.store(true, Ordering::Release);
                return Ok(winner);
            }
            Ok(Err(err)) => errors.push(err.to_string()),
            Err(_) => break,
        }
    }
    let ordered = prioritize_rendezvous_errors(errors);
    bail!(
        "all rendezvous servers failed v2/identity: {}",
        ordered.join("; ")
    )
}

/// Races read-only `v2/identity` concurrently across `[invite.service_base] + configured_servers`
/// (deduplicated) to pick the fastest reachable server, then sends `v2/open` ONLY to the winning
/// server (falling back sequentially to remaining candidates on failure) so the Host never
/// receives duplicate concurrent punch offers.
fn open_p2p_lease_concurrent(
    invite: &ParsedHostInvite,
    identity: &ClientIdentity,
    configured_servers: &[String],
) -> Result<OpenedP2pLease> {
    let candidates = build_candidate_servers(&invite.service_base, configured_servers);
    let (winning_server, peer, winning_clock) = race_identity(&candidates, &invite.room)?;
    if invite.host_key.is_some() && peer.public_direct.as_deref() == Some("disabled") {
        bail!("host public direct entry is disabled ({winning_server})");
    }
    let peer_key = validate_peer_cert(&peer.cert, invite.host_key.as_deref())?;

    let mut ordered_servers = Vec::with_capacity(candidates.len());
    ordered_servers.push(winning_server.clone());
    for server in candidates {
        if server != winning_server {
            ordered_servers.push(server);
        }
    }

    let mut errors = Vec::new();
    for server in ordered_servers {
        let mut secret = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(secret.as_mut());
        let mut succeeded = None;
        let mut local_clock = winning_clock;
        for clock_attempt in 0..2 {
            let lease_id = Uuid::new_v4().simple().to_string();
            let timestamp = anchored_offer_timestamp(local_clock)?;
            let offer = create_offer(
                &invite.room,
                &lease_id,
                timestamp,
                &peer_key,
                identity,
                &secret,
            )?;
            match post_rendezvous_at::<Opened>(&server, &invite.room, "v2", "open", Some(&offer)) {
                Ok((opened, _)) => {
                    let ticket = Zeroizing::new(opened.ticket);
                    if ticket.len() != 64 || !ticket.bytes().all(|b| b.is_ascii_hexdigit()) {
                        errors.push(format!("rendezvous returned invalid P2P ticket ({server})"));
                        break;
                    }
                    succeeded = Some(OpenedP2pLease {
                        service_base: server.clone(),
                        lease_id,
                        ticket,
                        secret: secret.clone(),
                    });
                    break;
                }
                Err(err) => {
                    if clock_attempt == 0
                        && err.status == Some(400)
                        && err.server_clock.is_some()
                    {
                        local_clock = err.server_clock;
                        continue;
                    }
                    errors.push(format!("{server}: {}", err.message));
                    break;
                }
            }
        }
        if let Some(lease) = succeeded {
            return Ok(lease);
        }
    }
    let ordered = prioritize_rendezvous_errors(errors);
    bail!("all rendezvous servers failed v2/open: {}", ordered.join("; "))
}

fn rendezvous_error_priority(msg: &str) -> u8 {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("(403)") || lower.contains("http 403") {
        return 0;
    }
    if lower.contains("(404)") || lower.contains("http 404") || lower.contains("host offline") {
        return 1;
    }
    if lower.contains("tls")
        || lower.contains("ssl")
        || lower.contains("certificate")
        || lower.contains("cert ")
        || lower.contains("notvalidforname")
        || lower.contains("unknownissuer")
    {
        return 4;
    }
    if lower.contains("timeout")
        || lower.contains("timed out")
        || lower.contains("http 5")
        || lower.contains("connection refused")
        || lower.contains("connection reset")
        || lower.contains("dns")
    {
        return 2;
    }
    3
}

/// Orders concurrent rendezvous failures so authoritative 403/404/offline or transient network
/// errors always precede secondary TLS certificate mismatch errors (e.g. `atipiu.org:8443`).
pub(crate) fn prioritize_rendezvous_errors(mut errors: Vec<String>) -> Vec<String> {
    errors.sort_by_key(|msg| rendezvous_error_priority(msg));
    errors
}

/// Establishes a live P2P tunnel (ICE + QUIC/RawUDP) by racing `[invite.service_base] + configured_servers`
/// concurrently — the first server that succeeds wins immediately — and maps the remote host's ports
/// onto a dedicated loopback IPv4 (`127.x.y.z`).
pub fn connect_p2p_invite_with_servers(
    invite: &ParsedHostInvite,
    identity: &ClientIdentity,
    configured_servers: &[String],
) -> Result<P2pTunnelHandle> {
    let opened = open_p2p_lease_concurrent(invite, identity, configured_servers)?;
    let local_address = loopback_for_host(&invite.host_id);
    let cfg = Config::from_input(
        InputConfig {
            lease: Lease {
                service_base: opened.service_base.clone(),
                lease_id: opened.lease_id.clone(),
                ticket: opened.ticket.to_string(),
                transport_key: URL_SAFE_NO_PAD.encode(opened.secret.as_ref()),
                source_client_id: "source".into(),
                host_client_id: "host".into(),
                expires_at: None,
            },
            client_id: "source".into(),
            role: Role::Source,
            listen_host: local_address.to_string(),
            forward_host: "127.0.0.1".into(),
            private_companion: false,
            private_file_transfer_port: 0,
            allow_ephemeral_port_fallback: true,
            ephemeral_file_port: false,
            reverse_file_target_port: 0,
            tcp_ports: Vec::new(),
            udp_ports: Vec::new(),
            reverse_file_transfer: true,
            default_gateway_v4: None,
            transport_mode: TransportPreference::Auto,
            tcp_relay_addr: None,
        },
        true,
        DESKTOP_FILE_RECEIVE_PORT,
    );
    let session = TunnelSession::start(cfg, None)
        .map_err(|e| anyhow!("P2P tunnel negotiation failed: {e}"))?;
    if !session.alive() {
        bail!("P2P tunnel started but is not alive");
    }
    let actual_address = session
        .listen_host()
        .parse::<Ipv4Addr>()
        .unwrap_or(local_address);
    Ok(P2pTunnelHandle {
        local_address: actual_address,
        host_id: invite.host_id.clone(),
        lease_id: opened.lease_id,
        service_base: opened.service_base,
        session,
    })
}

/// Establishes a live P2P tunnel using the default official rendezvous servers alongside `invite.service_base`.
pub fn connect_p2p_invite(
    invite: &ParsedHostInvite,
    identity: &ClientIdentity,
) -> Result<P2pTunnelHandle> {
    connect_p2p_invite_with_servers(invite, identity, &default_rendezvous_servers())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_failure_does_not_mask_404_or_403_from_primary() {
        let ordered = prioritize_rendezvous_errors(vec![
            "rendezvous v2/identity request failed: tls: invalid certificate (NotValidForName)".into(),
            "invite is closed, expired, or host offline (404)".into(),
        ]);
        assert!(ordered[0].contains("(404)"));
        assert!(ordered[1].contains("tls"));

        let ordered_403 = prioritize_rendezvous_errors(vec![
            "rendezvous v2/identity request failed: certificate unknown".into(),
            "rendezvous v2/identity request failed: connection timed out".into(),
            "host public direct access is disabled (403)".into(),
        ]);
        assert!(ordered_403[0].contains("(403)"));
        assert!(ordered_403[1].contains("timed out"));
        assert!(ordered_403[2].contains("certificate"));
    }

    #[test]
    fn http_date_supports_imf_rfc850_and_asctime_formats() {
        assert_eq!(
            parse_http_date_unix("Fri, 18 Dec 2026 16:37:42 GMT"),
            Some(1_797_611_862)
        );
        assert_eq!(
            parse_http_date_unix("Friday, 18-Dec-26 16:37:42 GMT"),
            Some(1_797_611_862)
        );
        assert_eq!(
            parse_http_date_unix("Fri Dec 18 16:37:42 2026"),
            Some(1_797_611_862)
        );
        assert_eq!(parse_http_date_unix("Thu, 29 Feb 2025 12:00:00 GMT"), None);
    }
}
