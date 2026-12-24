//! PiuLink Device Access v1 client (Marker `0x01` over TCP 48011),
//! wire-aligned with Windows Client (`apps/windows-client/rust-client/src/stream/access.rs`)
//! and Android Client (NO 4-digit Sunshine PIN).

use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use rustls::pki_types::ServerName;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use crate::companion::connect_with_timeout;
use crate::gamestream::ClientIdentity;

pub const MARKER_DEVICE_ACCESS: u8 = 0x01;
const FRAME_LIMIT: usize = 4096;

/// DER SubjectPublicKeyInfo header for uncompressed ECDSA P-256 public key (26 bytes + 0x04 = 27 bytes;
/// `ring` already returns the 65-byte SEC1 uncompressed point starting with `0x04`, so prefix is 26 bytes).
const P256_SPKI_PREFIX_26: &[u8] = &[
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01, 0x06, 0x08, 0x2A,
    0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

pub struct DeviceKey {
    pair: EcdsaKeyPair,
}

impl DeviceKey {
    /// Loads or generates a persistent ECDSA P-256 device signing key in `identity_dir/device-key.p8`.
    pub fn load_or_create(identity_dir: &Path) -> Result<Self> {
        let key_path = identity_dir.join("device-key.p8");
        let rng = SystemRandom::new();
        if key_path.is_file() {
            let pkcs8 = fs::read(&key_path)
                .with_context(|| format!("read device key {}", key_path.display()))?;
            if let Ok(pair) =
                EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &pkcs8, &rng)
            {
                return Ok(Self { pair });
            }
        }
        fs::create_dir_all(identity_dir)?;
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
            .map_err(|_| anyhow::anyhow!("generate ECDSA P-256 device key failed"))?;
        crate::gamestream::write_private_file(&key_path, pkcs8.as_ref(), 0o600)?;
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng)
            .map_err(|_| anyhow::anyhow!("load generated ECDSA P-256 device key failed"))?;
        Ok(Self { pair })
    }

    /// Returns the 91-byte DER-encoded P-256 SubjectPublicKeyInfo (matching Windows `DeviceKey::public_key`).
    pub fn public_key_spki(&self) -> Vec<u8> {
        let pub_bytes = self.pair.public_key().as_ref();
        let mut out = Vec::with_capacity(P256_SPKI_PREFIX_26.len() + pub_bytes.len());
        out.extend_from_slice(P256_SPKI_PREFIX_26);
        out.extend_from_slice(pub_bytes);
        out
    }

    /// Signs `message` with ECDSA-P256-SHA256 ASN.1 DER encoding.
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>> {
        let rng = SystemRandom::new();
        let sig = self
            .pair
            .sign(&rng, message)
            .map_err(|_| anyhow::anyhow!("ECDSA P-256 sign failed"))?;
        Ok(sig.as_ref().to_vec())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAccessOutcome {
    pub status: String,
    pub authorized: bool,
    pub launch_permit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_cert_pem: Option<String>,
}

fn write_frame<W: Write, T: Serialize>(w: &mut W, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.is_empty() || bytes.len() > FRAME_LIMIT {
        bail!("device-access frame size out of bounds: {}", bytes.len());
    }
    w.write_all(&(bytes.len() as u32).to_be_bytes())?;
    w.write_all(&bytes)?;
    w.flush()?;
    Ok(())
}

fn read_frame<R: Read, T: for<'de> Deserialize<'de>>(r: &mut R) -> Result<T> {
    let mut len_buf = [0u8; 4];
    r.read_exact(&mut len_buf)
        .context("read device-access frame length")?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > FRAME_LIMIT {
        bail!("invalid device-access frame length: {len}");
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)
        .context("read device-access frame payload")?;
    Ok(serde_json::from_slice(&body)?)
}

/// Executes the PiuLink Device Access v1 handshake (Marker `0x01`) over TCP 48011.
#[allow(clippy::too_many_arguments)]
pub fn exchange_device_access(
    host: &str,
    companion_port: u16,
    host_fingerprint: &str,
    identity: &ClientIdentity,
    device_key: &DeviceKey,
    password: Option<&str>,
    invitation: Option<&str>,
    request_approval: bool,
    timeout: Duration,
) -> Result<DeviceAccessOutcome> {
    let mut tcp = connect_with_timeout(host, companion_port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    tcp.write_all(&[MARKER_DEVICE_ACCESS])?;
    tcp.flush()?;

    let pinned_fp = crate::gamestream::parse_hex_fingerprint(host_fingerprint).ok_or_else(|| {
        anyhow::anyhow!("invalid 64-hex host fingerprint for Marker 0x01 TLS pinning")
    })?;
    let tls_cfg = identity.rustls_config(Some(pinned_fp))?;
    let server_name =
        ServerName::try_from("piulink-device-access").context("invalid device-access SNI")?;
    let mut conn = rustls::ClientConnection::new(tls_cfg, server_name)
        .context("create TLS connection for Marker 0x01")?;
    let mut tls = rustls::Stream::new(&mut conn, &mut tcp);

    #[derive(Deserialize)]
    struct Challenge {
        nonce: Option<String>,
    }
    let challenge: Challenge = read_frame(&mut tls).context("read device-access challenge")?;
    let Some(nonce) = challenge.nonce else {
        return Ok(DeviceAccessOutcome {
            status: "Unavailable".to_string(),
            authorized: false,
            launch_permit: None,
            peer_cert_pem: None,
        });
    };

    let transcript = format!(
        "piulink-device-access-v1\n{host_fingerprint}\n{nonce}\n{}",
        identity.fingerprint
    );
    let spki = device_key.public_key_spki();
    let sig = device_key.sign(transcript.as_bytes())?;
    let hostname = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "PiuLink-Linux".to_string());

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Proof<'a> {
        key: String,
        signature: String,
        name: Option<&'a str>,
        password: Option<&'a str>,
        invitation: Option<&'a str>,
        request_approval: bool,
        direct_address: bool,
    }

    write_frame(
        &mut tls,
        &Proof {
            key: STANDARD.encode(&spki),
            signature: STANDARD.encode(&sig),
            name: Some(&hostname),
            password: password.filter(|s| !s.is_empty()),
            invitation: invitation.filter(|s| !s.is_empty()),
            request_approval,
            direct_address: invitation.is_none(),
        },
    )?;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        status: String,
        launch_permit: Option<String>,
    }
    let reply: Reply = read_frame(&mut tls).context("read device-access reply")?;
    let peer_cert_pem = tls
        .conn
        .peer_certificates()
        .and_then(|certs| certs.first())
        .map(|der| crate::gamestream::der_to_pem_cert(der.as_ref()));
    let authorized = reply.status == "Authorized";
    Ok(DeviceAccessOutcome {
        status: reply.status,
        authorized,
        launch_permit: if authorized { reply.launch_permit } else { None },
        peer_cert_pem: if authorized { peer_cert_pem } else { None },
    })
}
