//! Pure-Rust P2P Direct Invite Tunnel client for Linux,
//! wire-aligned with Windows Client (`apps/windows-client/rust-client/src/invite.rs`)
//! and `piulink-tunnel` (ICE / QUIC / RawUDP).

use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}, Engine as _};
use piulink_tunnel::{Config, InputConfig, Lease, Role, TunnelSession, DESKTOP_FILE_RECEIVE_PORT};
use rand::{rngs::OsRng, RngCore};
use rsa::{
    pkcs1::DecodeRsaPrivateKey,
    pkcs8::{DecodePrivateKey, DecodePublicKey},
    traits::PublicKeyParts,
    Oaep, Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::Ipv4Addr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use x509_parser::parse_x509_certificate;
use zeroize::Zeroizing;

use crate::gamestream::ClientIdentity;
use crate::invite::ParsedHostInvite;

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

pub struct P2pTunnelHandle {
    pub local_address: Ipv4Addr,
    pub host_id: String,
    pub lease_id: String,
    pub session: TunnelSession,
}

fn post_rendezvous<T: DeserializeOwned>(
    invite: &ParsedHostInvite,
    action: &str,
    body: Option<&Offer<'_>>,
) -> Result<T> {
    let client: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(DIRECTORY_TIMEOUT))
        .build()
        .into();
    let header_val = Zeroizing::new(format!("Bearer {}", invite.room));
    let mut header = ureq::http::HeaderValue::from_str(&header_val)
        .map_err(|_| anyhow!("invalid invite room bearer token"))?;
    header.set_sensitive(true);
    let url = format!("{}v2/{action}", invite.service_base);
    let req = client.post(&url).header("Authorization", header);
    let response = if let Some(b) = body {
        req.send_json(b)
    } else {
        req.send_empty()
    };
    let reply = match response {
        Ok(r) if r.status().is_success() => r,
        Err(ureq::Error::StatusCode(403)) => {
            bail!("host public direct access is disabled (403)")
        }
        Err(ureq::Error::StatusCode(404)) => {
            bail!("invite is closed, expired, or host offline (404)")
        }
        Err(ureq::Error::StatusCode(code)) => {
            bail!("rendezvous {action} failed with HTTP {code}")
        }
        Ok(r) => bail!("rendezvous {action} returned HTTP {}", r.status()),
        Err(err) => bail!("rendezvous {action} request failed: {err}"),
    };
    reply
        .into_body()
        .into_with_config()
        .limit(DIRECTORY_LIMIT)
        .read_json()
        .map_err(|e| anyhow!("invalid JSON from rendezvous {action}: {e}"))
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

/// Establishes a live P2P tunnel (ICE + QUIC/RawUDP) via the rendezvous server
/// and maps the remote host's ports onto a dedicated loopback IPv4 (`127.x.y.z`).
pub fn connect_p2p_invite(
    invite: &ParsedHostInvite,
    identity: &ClientIdentity,
) -> Result<P2pTunnelHandle> {
    let peer: PeerInfo = post_rendezvous(invite, "identity", None)?;
    if invite.host_key.is_some() && peer.public_direct.as_deref() == Some("disabled") {
        bail!("host public direct entry is disabled");
    }
    let peer_key = validate_peer_cert(&peer.cert, invite.host_key.as_deref())?;
    let lease_id = Uuid::new_v4().simple().to_string();
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| anyhow!("invalid system clock"))?
        .as_secs() as i64;
    let mut secret = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(secret.as_mut());

    let offer = create_offer(&invite.room, &lease_id, timestamp, &peer_key, identity, &secret)?;
    let opened: Opened = post_rendezvous(invite, "open", Some(&offer))?;
    let ticket = Zeroizing::new(opened.ticket);
    if ticket.len() != 64 || !ticket.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("rendezvous returned invalid P2P ticket");
    }

    let local_address = loopback_for_host(&invite.host_id);
    let cfg = Config::from_input(
        InputConfig {
            lease: Lease {
                service_base: invite.service_base.clone(),
                lease_id: lease_id.clone(),
                ticket: ticket.to_string(),
                transport_key: URL_SAFE_NO_PAD.encode(secret.as_ref()),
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
            ephemeral_file_port: false,
            reverse_file_target_port: 0,
            tcp_ports: Vec::new(),
            udp_ports: Vec::new(),
            reverse_file_transfer: true,
        },
        true,
        DESKTOP_FILE_RECEIVE_PORT,
    );
    let session = TunnelSession::start(cfg, None)
        .map_err(|e| anyhow!("P2P tunnel negotiation failed: {e}"))?;
    if !session.alive() {
        bail!("P2P tunnel started but is not alive");
    }
    Ok(P2pTunnelHandle {
        local_address,
        host_id: invite.host_id.clone(),
        lease_id,
        session,
    })
}
