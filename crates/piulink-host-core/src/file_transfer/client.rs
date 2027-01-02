use super::drop_target::{DropExtensionV2, TransferAckMetaV2};
use super::manager::{open_regular_source_file, FileTransferManager};
use super::{TRANSFER_MAGIC_FILE, TRANSFER_MAGIC_FILE_V2};
use crate::tls_identity::{compute_cert_sha256_upper, HostTlsIdentity};
use anyhow::{bail, Result};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use subtle::ConstantTimeEq;

#[derive(Debug)]
struct PinnedHostCertVerifier {
    expected_fp_upper: String,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for PinnedHostCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls_pki_types::CertificateDer<'_>,
        _intermediates: &[rustls_pki_types::CertificateDer<'_>],
        _server_name: &rustls_pki_types::ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls_pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let actual = compute_cert_sha256_upper(end_entity);
        if actual
            .as_bytes()
            .ct_eq(self.expected_fp_upper.as_bytes())
            .unwrap_u8()
            == 1
        {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadSignature,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Pure-Rust mTLS File Transfer client (`FileTransferSender.cs` replacement).
pub struct FileTransferTlsClient;

impl FileTransferTlsClient {
    fn connect_tls(
        addr: SocketAddr,
        expected_server_fp: &str,
        client_identity: &HostTlsIdentity,
    ) -> Result<rustls::StreamOwned<rustls::ClientConnection, TcpStream>> {
        let mut cert_reader = std::io::Cursor::new(client_identity.cert_pem.as_bytes());
        let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut key_reader = std::io::Cursor::new(client_identity.key_pem.as_bytes());
        let key = rustls_pemfile::private_key(&mut key_reader)?
            .ok_or_else(|| anyhow::anyhow!("Missing client private key"))?;

        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = Arc::new(PinnedHostCertVerifier {
            expected_fp_upper: expected_server_fp.trim().to_ascii_uppercase(),
            provider: provider.clone(),
        });
        let client_cfg = Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()?
                .dangerous()
                .with_custom_certificate_verifier(verifier)
                .with_client_auth_cert(certs, key)?,
        );
        let server_name = rustls_pki_types::ServerName::try_from("localhost")?;
        let conn = rustls::ClientConnection::new(client_cfg, server_name)?;
        let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
        tcp.set_read_timeout(Some(Duration::from_secs(120)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(120)))?;
        Ok(rustls::StreamOwned::new(conn, tcp))
    }

    pub fn send_bytes(
        addr: SocketAddr,
        expected_server_fp: &str,
        client_identity: &HostTlsIdentity,
        device_id: &str,
        token: &str,
        file_name: &str,
        payload: &[u8],
    ) -> Result<()> {
        let mut tls = Self::connect_tls(addr, expected_server_fp, client_identity)?;
        let size = payload.len() as i64;
        tls.write_all(TRANSFER_MAGIC_FILE)?;
        tls.write_all(&(device_id.len() as u16).to_be_bytes())?;
        tls.write_all(&(token.len() as u16).to_be_bytes())?;
        tls.write_all(&(file_name.len() as u16).to_be_bytes())?;
        tls.write_all(&size.to_be_bytes())?;
        tls.write_all(device_id.as_bytes())?;
        tls.write_all(token.as_bytes())?;
        tls.write_all(file_name.as_bytes())?;
        tls.write_all(payload)?;
        tls.flush()?;

        let mut ack = [0u8; 1];
        tls.read_exact(&mut ack)?;
        tls.conn.send_close_notify();
        let _ = tls.flush();
        if ack[0] != 1 {
            bail!("Remote receiver rejected file transfer.");
        }
        Ok(())
    }

    pub fn send_file(
        addr: SocketAddr,
        expected_server_fp: &str,
        client_identity: &HostTlsIdentity,
        device_id: &str,
        token: &str,
        source_path: &Path,
    ) -> Result<()> {
        let mut src = open_regular_source_file(source_path)?;
        let raw_size = src.metadata()?.len();
        const MAX_SINGLE_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
        if raw_size > MAX_SINGLE_FILE_BYTES {
            bail!("File exceeds maximum single-file transfer limit (2 GiB).");
        }
        let size = raw_size as i64;
        let name = source_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| anyhow::anyhow!("Invalid file name"))?;

        let mut tls = Self::connect_tls(addr, expected_server_fp, client_identity)?;

        tls.write_all(TRANSFER_MAGIC_FILE)?;
        tls.write_all(&(device_id.len() as u16).to_be_bytes())?;
        tls.write_all(&(token.len() as u16).to_be_bytes())?;
        tls.write_all(&(name.len() as u16).to_be_bytes())?;
        tls.write_all(&size.to_be_bytes())?;
        tls.write_all(device_id.as_bytes())?;
        tls.write_all(token.as_bytes())?;
        tls.write_all(name.as_bytes())?;

        let mut buf = [0u8; 65536];
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            tls.write_all(&buf[..n])?;
        }
        tls.flush()?;

        let mut ack = [0u8; 1];
        tls.read_exact(&mut ack)?;
        tls.conn.send_close_notify();
        let _ = tls.flush();
        if ack[0] != 1 {
            bail!("Remote receiver rejected file transfer.");
        }
        Ok(())
    }

    /// Sends bytes using the backward-compatible `PIULINK2` protocol extension carrying
    /// normalized drop coordinates and returns the Host-resolved destination metadata.
    #[allow(clippy::too_many_arguments)]
    pub fn send_bytes_v2(
        addr: SocketAddr,
        expected_server_fp: &str,
        client_identity: &HostTlsIdentity,
        device_id: &str,
        token: &str,
        file_name: &str,
        payload: &[u8],
        ext: &DropExtensionV2,
    ) -> Result<TransferAckMetaV2> {
        let mut tls = Self::connect_tls(addr, expected_server_fp, client_identity)?;
        let size = payload.len() as i64;
        tls.write_all(TRANSFER_MAGIC_FILE_V2)?;
        tls.write_all(&(device_id.len() as u16).to_be_bytes())?;
        tls.write_all(&(token.len() as u16).to_be_bytes())?;
        tls.write_all(&(file_name.len() as u16).to_be_bytes())?;
        tls.write_all(&size.to_be_bytes())?;
        tls.write_all(device_id.as_bytes())?;
        tls.write_all(token.as_bytes())?;
        tls.write_all(file_name.as_bytes())?;
        tls.write_all(&ext.encode())?;
        tls.write_all(payload)?;
        tls.flush()?;

        let meta = Self::read_v2_ack(&mut tls)?;
        tls.conn.send_close_notify();
        let _ = tls.flush();
        Ok(meta)
    }

    /// Sends a local file using the `PIULINK2` protocol extension and returns the Host-resolved
    /// destination metadata.
    #[allow(clippy::too_many_arguments)]
    pub fn send_file_v2(
        addr: SocketAddr,
        expected_server_fp: &str,
        client_identity: &HostTlsIdentity,
        device_id: &str,
        token: &str,
        source_path: &Path,
        ext: &DropExtensionV2,
    ) -> Result<TransferAckMetaV2> {
        let mut src = open_regular_source_file(source_path)?;
        let raw_size = src.metadata()?.len();
        const MAX_SINGLE_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
        if raw_size > MAX_SINGLE_FILE_BYTES {
            bail!("File exceeds maximum single-file transfer limit (2 GiB).");
        }
        let size = raw_size as i64;
        let name = source_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| anyhow::anyhow!("Invalid file name"))?;

        let mut tls = Self::connect_tls(addr, expected_server_fp, client_identity)?;
        tls.write_all(TRANSFER_MAGIC_FILE_V2)?;
        tls.write_all(&(device_id.len() as u16).to_be_bytes())?;
        tls.write_all(&(token.len() as u16).to_be_bytes())?;
        tls.write_all(&(name.len() as u16).to_be_bytes())?;
        tls.write_all(&size.to_be_bytes())?;
        tls.write_all(device_id.as_bytes())?;
        tls.write_all(token.as_bytes())?;
        tls.write_all(name.as_bytes())?;
        tls.write_all(&ext.encode())?;

        let mut buf = [0u8; 65536];
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            tls.write_all(&buf[..n])?;
        }
        tls.flush()?;

        let meta = Self::read_v2_ack(&mut tls)?;
        tls.conn.send_close_notify();
        let _ = tls.flush();
        Ok(meta)
    }

    fn read_v2_ack(tls: &mut impl Read) -> Result<TransferAckMetaV2> {
        let mut ack = [0u8; 1];
        tls.read_exact(&mut ack)?;
        if ack[0] != 1 {
            bail!("Remote receiver rejected file transfer.");
        }
        let mut len_buf = [0u8; 2];
        tls.read_exact(&mut len_buf)?;
        let meta_len = u16::from_be_bytes(len_buf) as usize;
        if meta_len == 0 {
            return Ok(TransferAckMetaV2 {
                resolved_dir: String::new(),
                target_kind: "inbox".into(),
                file_name: String::new(),
            });
        }
        let mut meta_buf = vec![0u8; meta_len];
        tls.read_exact(&mut meta_buf)?;
        let meta: TransferAckMetaV2 = serde_json::from_slice(&meta_buf)?;
        Ok(meta)
    }
}

fn is_valid_peer_for_outbound(peer: &super::FileTransferPeer) -> bool {
    let fp = peer.certificate_fingerprint.trim();
    peer.port != 0
        && !peer.address.trim().is_empty()
        && !peer.token.trim().is_empty()
        && fp.len() == 64
        && fp.bytes().all(|b| b.is_ascii_hexdigit())
}

fn paired_destination(peer: &super::FileTransferPeer) -> Option<SocketAddr> {
    if !is_valid_peer_for_outbound(peer) {
        return None;
    }
    let ip = peer.address.parse::<std::net::IpAddr>().ok()?.to_canonical();
    if ip.is_loopback() {
        // A tunnel's remote receiver port is local to the other computer.
        // Only use the live host-side forwarder for the same certificate.
        let port = crate::direct_invite::reverse_file_port(&peer.certificate_fingerprint)?;
        return Some(SocketAddr::from(([127, 0, 0, 1], port)));
    }
    Some(SocketAddr::new(ip, peer.port))
}

/// Attempts to deliver a file to all paired peers recorded in `FileTransferManager`.
/// Returns `(sent_count, errors)`.
pub fn send_file_to_paired_peers(
    ft: &FileTransferManager,
    root_dir: &Path,
    source_path: &Path,
) -> (usize, Vec<String>) {
    let Ok(peers) = ft.list_peers() else {
        return (0, Vec::new());
    };
    if peers.is_empty() {
        return (0, Vec::new());
    }
    let Ok(identity) = HostTlsIdentity::load_or_create(root_dir) else {
        return (0, vec!["Host TLS identity unavailable.".to_string()]);
    };
    let mut sent = 0usize;
    let mut errors = Vec::new();
    for peer in peers {
        let Some(addr) = paired_destination(&peer) else {
            if is_valid_peer_for_outbound(&peer) {
                errors.push("Paired receiver unavailable. Reconnect the P2P session and retry.".into());
            }
            continue;
        };
        match FileTransferTlsClient::send_file(
            addr,
            &peer.certificate_fingerprint,
            &identity,
            &peer.device_id,
            &peer.token,
            source_path,
        ) {
            Ok(()) => sent += 1,
            Err(err) => errors.push(format!("{} ({addr}): {err}", peer.device_name)),
        }
    }
    (sent, errors)
}

/// Attempts to deliver a UTF-8 text payload as a `.txt` file to all paired peers.
/// Returns `(sent_count, errors)`.
pub fn send_text_to_paired_peers(
    ft: &FileTransferManager,
    root_dir: &Path,
    file_name: &str,
    text: &str,
) -> (usize, Vec<String>) {
    let Ok(peers) = ft.list_peers() else {
        return (0, Vec::new());
    };
    if peers.is_empty() {
        return (0, Vec::new());
    }
    let Ok(identity) = HostTlsIdentity::load_or_create(root_dir) else {
        return (0, vec!["Host TLS identity unavailable.".to_string()]);
    };
    let mut sent = 0usize;
    let mut errors = Vec::new();
    for peer in peers {
        let Some(addr) = paired_destination(&peer) else {
            if is_valid_peer_for_outbound(&peer) {
                errors.push("Paired receiver unavailable. Reconnect the P2P session and retry.".into());
            }
            continue;
        };
        match FileTransferTlsClient::send_bytes(
            addr,
            &peer.certificate_fingerprint,
            &identity,
            &peer.device_id,
            &peer.token,
            file_name,
            text.as_bytes(),
        ) {
            Ok(()) => sent += 1,
            Err(err) => errors.push(format!("{} ({addr}): {err}", peer.device_name)),
        }
    }
    (sent, errors)
}

#[cfg(test)]
mod client_tests {
    use super::*;
    use crate::file_transfer::FileTransferPeer;

    #[test]
    fn outbound_peer_validation_rejects_empty_or_malformed_fingerprint_and_token() {
        let valid_fp = "A".repeat(64);
        let base = FileTransferPeer {
            device_id: "dev-1".into(),
            device_name: "Laptop".into(),
            address: "192.168.1.50".into(),
            port: 48012,
            certificate_fingerprint: valid_fp.clone(),
            token: "a".repeat(48),
        };
        assert!(is_valid_peer_for_outbound(&base));
        assert_eq!(paired_destination(&base).unwrap().to_string(), "192.168.1.50:48012");
        for addr in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            let mut expired = base.clone();
            expired.address = addr.into();
            expired.port = 48013;
            assert!(paired_destination(&expired).is_none());
        }

        let mut bad_fp = base.clone();
        bad_fp.certificate_fingerprint = String::new();
        assert!(!is_valid_peer_for_outbound(&bad_fp));

        let mut short_fp = base.clone();
        short_fp.certificate_fingerprint = "ABCD".into();
        assert!(!is_valid_peer_for_outbound(&short_fp));

        let mut non_hex_fp = base.clone();
        non_hex_fp.certificate_fingerprint = "Z".repeat(64);
        assert!(!is_valid_peer_for_outbound(&non_hex_fp));

        let mut empty_tok = base.clone();
        empty_tok.token = String::new();
        assert!(!is_valid_peer_for_outbound(&empty_tok));

        let mut zero_port = base;
        zero_port.port = 0;
        assert!(!is_valid_peer_for_outbound(&zero_port));
    }
}
