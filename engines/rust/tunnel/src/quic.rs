use crate::Role;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, Mac};
use quinn::{
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
    udp::{RecvMeta, Transmit},
    AsyncUdpSocket, UdpPoller,
};
use rand::{rngs::OsRng, RngCore};
use rcgen::{CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{
        ring::default_provider, verify_tls12_signature, verify_tls13_signature,
        WebPkiSupportedAlgorithms,
    },
    pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    CertificateError, DigitallySignedStruct, Error, SignatureScheme,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{self, IoSliceMut},
    net::SocketAddr,
    pin::Pin,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    task::{Context, Poll},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
use tokio::sync::mpsc;

const AUTH_MAX: usize = 4096;
const ALPN: &[u8] = b"piulink-tunnel-v1";
pub const APPLICATION_ERROR: u32 = 0x5049;

pub struct EphemeralCert {
    pub cert: CertificateDer<'static>,
    pub key: PrivateKeyDer<'static>,
    pub fingerprint: String,
}

pub fn generate_ephemeral_cert() -> Result<EphemeralCert, String> {
    let key_pair = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        .map_err(|e| format!("generate ephemeral key: {e}"))?;
    let mut params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "PiuLink ephemeral tunnel");
    params.distinguished_name = dn;
    let now = OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::minutes(1);
    params.not_after = now + time::Duration::minutes(10);
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    let cert = params
        .self_signed(&key_pair)
        .map_err(|e| format!("sign ephemeral certificate: {e}"))?;
    let der = cert.der().clone();
    let fingerprint = hex_lower(&Sha256::digest(der.as_ref()));
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_pair.serialize_der()));
    Ok(EphemeralCert {
        cert: der,
        key: key_der,
        fingerprint,
    })
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[derive(Debug)]
pub struct Socket {
    local: SocketAddr,
    peer: SocketAddr,
    tx: mpsc::Sender<Vec<u8>>,
    rx: Mutex<mpsc::Receiver<Vec<u8>>>,
    tx_drop_full: AtomicU64,
    rx_drop_oversized: AtomicU64,
    rx_drop_empty: AtomicU64,
    last_drop_log_ms: AtomicU64,
}

impl Socket {
    pub fn new(
        local: SocketAddr,
        peer: SocketAddr,
        tx: mpsc::Sender<Vec<u8>>,
        rx: mpsc::Receiver<Vec<u8>>,
    ) -> Self {
        Self {
            local,
            peer,
            tx,
            rx: Mutex::new(rx),
            tx_drop_full: AtomicU64::new(0),
            rx_drop_oversized: AtomicU64::new(0),
            rx_drop_empty: AtomicU64::new(0),
            last_drop_log_ms: AtomicU64::new(0),
        }
    }

    pub fn tx_drop_full(&self) -> u64 {
        self.tx_drop_full.load(Ordering::Relaxed)
    }

    pub fn rx_drop_oversized(&self) -> u64 {
        self.rx_drop_oversized.load(Ordering::Relaxed)
    }

    pub fn rx_drop_empty(&self) -> u64 {
        self.rx_drop_empty.load(Ordering::Relaxed)
    }

    fn should_log_drop(&self) -> bool {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let prev = self.last_drop_log_ms.load(Ordering::Relaxed);
        if now_ms.saturating_sub(prev) < 1000 {
            return false;
        }
        self.last_drop_log_ms
            .compare_exchange(prev, now_ms, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    }
}

#[derive(Debug)]
struct Ready;

impl UdpPoller for Ready {
    fn poll_writable(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl AsyncUdpSocket for Socket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Ready)
    }

    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        if transmit.destination != self.peer {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        match self.tx.try_send(transmit.contents.to_vec()) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                let total = self.tx_drop_full.fetch_add(1, Ordering::Relaxed) + 1;
                if self.should_log_drop() {
                    eprintln!("[piulink-quic] tx queue full (would_block), total={total}");
                }
                Err(io::ErrorKind::WouldBlock.into())
            }
            Err(mpsc::error::TrySendError::Closed(_)) => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    fn poll_recv(
        &self,
        cx: &mut Context<'_>,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let Ok(mut rx) = self.rx.lock() else {
            return Poll::Ready(Err(io::ErrorKind::NotConnected.into()));
        };
        let mut received = 0;
        let mut idx = 0;
        while idx < bufs.len() && idx < meta.len() {
            match rx.poll_recv(cx) {
                Poll::Ready(Some(packet)) => {
                    if packet.is_empty() {
                        self.rx_drop_empty.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    if packet.len() > bufs[idx].len() {
                        let total = self.rx_drop_oversized.fetch_add(1, Ordering::Relaxed) + 1;
                        if self.should_log_drop() {
                            eprintln!(
                                "[piulink-quic] rx packet oversized ({} > {}), total={total}",
                                packet.len(),
                                bufs[idx].len()
                            );
                        }
                        continue;
                    }
                    bufs[idx][..packet.len()].copy_from_slice(&packet);
                    meta[idx] = RecvMeta {
                        addr: self.peer,
                        len: packet.len(),
                        stride: packet.len(),
                        ecn: None,
                        dst_ip: Some(self.local.ip()),
                    };
                    received += 1;
                    idx += 1;
                }
                Poll::Ready(None) if received == 0 => {
                    return Poll::Ready(Err(io::ErrorKind::NotConnected.into()));
                }
                Poll::Pending if received == 0 => return Poll::Pending,
                _ => break,
            }
        }
        Poll::Ready(Ok(received))
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local)
    }
}

fn transport_config(idle_timeout: Duration) -> Result<quinn::TransportConfig, String> {
    if idle_timeout < Duration::from_millis(1) {
        return Err("invalid QUIC idle timeout".to_string());
    }
    let keep_alive = Duration::from_secs(10).min((idle_timeout / 3).max(Duration::from_millis(1)));
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_idle_timeout(Some(
            idle_timeout
                .try_into()
                .map_err(|_| "invalid QUIC idle timeout".to_string())?,
        ))
        .keep_alive_interval(Some(keep_alive))
        .datagram_receive_buffer_size(None)
        .receive_window(quinn::VarInt::from_u32(8 * 1024 * 1024))
        .max_concurrent_bidi_streams(64u32.into())
        .max_concurrent_uni_streams(0u32.into());
    Ok(transport)
}

fn endpoint_config() -> quinn::EndpointConfig {
    let mut cfg = quinn::EndpointConfig::default();
    // Disable RFC 9287 QUIC bit greasing so 1-RTT headers always have fixed bit 0x40 set
    // and never collide with punch (0x09) or raw UDP (0x21) multiplex magic bytes.
    cfg.grease_quic_bit(false);
    cfg
}

pub async fn connect(
    socket: Socket,
    fingerprint: &str,
    idle_timeout: Duration,
) -> Result<(quinn::Endpoint, quinn::Connection), String> {
    let peer = socket.peer;
    let mut endpoint = quinn::Endpoint::new_with_abstract_socket(
        endpoint_config(),
        None,
        Arc::new(socket),
        Arc::new(quinn::TokioRuntime),
    )
    .map_err(|e| format!("create QUIC endpoint: {e}"))?;
    let provider = Arc::new(default_provider());
    let verifier = Fingerprint {
        pin: fingerprint.to_owned(),
        algorithms: provider.signature_verification_algorithms,
    };
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| format!("configure QUIC TLS: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    tls.alpn_protocols = vec![ALPN.to_vec()];
    tls.resumption = rustls::client::Resumption::disabled();
    let crypto = QuicClientConfig::try_from(tls).map_err(|e| format!("QUIC crypto: {e}"))?;
    let mut client = quinn::ClientConfig::new(Arc::new(crypto));
    client.transport_config(Arc::new(transport_config(idle_timeout)?));
    endpoint.set_default_client_config(client);
    let connection = endpoint
        .connect(peer, "piulink")
        .map_err(|e| format!("QUIC dial: {e}"))?
        .await
        .map_err(|e| format!("establish QUIC tunnel: {e}"))?;
    Ok((endpoint, connection))
}

pub async fn accept(
    socket: Socket,
    cert: EphemeralCert,
    idle_timeout: Duration,
) -> Result<(quinn::Endpoint, quinn::Connection), String> {
    let provider = Arc::new(default_provider());
    let mut tls = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| format!("configure QUIC server TLS: {e}"))?
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert], cert.key)
        .map_err(|e| format!("load QUIC server cert: {e}"))?;
    tls.alpn_protocols = vec![ALPN.to_vec()];
    let crypto = QuicServerConfig::try_from(tls).map_err(|e| format!("QUIC server crypto: {e}"))?;
    let mut server = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    server.transport_config(Arc::new(transport_config(idle_timeout)?));
    server.max_incoming(4);
    server.incoming_buffer_size(16 * 1024);
    server.incoming_buffer_size_total(64 * 1024);
    let endpoint = quinn::Endpoint::new_with_abstract_socket(
        endpoint_config(),
        Some(server),
        Arc::new(socket),
        Arc::new(quinn::TokioRuntime),
    )
    .map_err(|e| format!("create QUIC server endpoint: {e}"))?;
    let incoming = endpoint
        .accept()
        .await
        .ok_or_else(|| "QUIC listener closed before connection".to_string())?;
    let connection = incoming
        .await
        .map_err(|e| format!("establish QUIC tunnel: {e}"))?;
    // Tunnel endpoints are strictly 1:1; reject any further inbound QUIC handshakes.
    endpoint.set_server_config(None);
    Ok((endpoint, connection))
}

#[derive(Debug)]
struct Fingerprint {
    pin: String,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Fingerprint {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        const CERT_CLOCK_SKEW_SECS: i64 = 120;
        let actual = hex_lower(&Sha256::digest(leaf.as_ref()));
        if !chain.is_empty() || !bool::from(actual.as_bytes().ct_eq(self.pin.as_bytes())) {
            return Err(Error::InvalidCertificate(CertificateError::UnknownIssuer));
        }
        let Ok((_, parsed)) = x509_parser::parse_x509_certificate(leaf.as_ref()) else {
            return Err(Error::InvalidCertificate(CertificateError::BadEncoding));
        };
        let now_secs = i64::try_from(now.as_secs()).unwrap_or(i64::MAX);
        let not_before = parsed.validity().not_before.timestamp();
        let not_after = parsed.validity().not_after.timestamp();
        if now_secs < not_before.saturating_sub(CERT_CLOCK_SKEW_SECS) {
            return Err(Error::InvalidCertificate(CertificateError::NotValidYet));
        }
        if now_secs > not_after.saturating_add(CERT_CLOCK_SKEW_SECS) {
            return Err(Error::InvalidCertificate(CertificateError::Expired));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, signed, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signed: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, signed, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Auth {
    version: u8,
    #[serde(rename = "type")]
    kind: String,
    lease_id: String,
    client_id: String,
    nonce: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    peer_nonce: String,
    proof: String,
    #[serde(default, skip_serializing_if = "is_false")]
    receive_files: bool,
}

fn is_false(v: &bool) -> bool {
    !*v
}

pub async fn authenticate(
    connection: &quinn::Connection,
    role: Role,
    lease_id: &str,
    client_id: &str,
    expected_peer_id: &str,
    fingerprint: &str,
    key: &[u8; 32],
    reverse_file_transfer: bool,
) -> Result<bool, String> {
    match role {
        Role::Source => {
            let (mut send, mut recv) = connection
                .open_bi()
                .await
                .map_err(|e| format!("open authentication stream: {e}"))?;
            let mut request = build_auth("auth", lease_id, client_id, "", fingerprint, key);
            request.receive_files = reverse_file_transfer;
            write_framed(&mut send, &request).await?;
            let _ = send.finish();
            let response: Auth = read_framed(&mut recv).await?;
            if response.version != 1
                || response.kind != "auth_ok"
                || response.lease_id != lease_id
                || response.client_id != expected_peer_id
                || response.peer_nonce != request.nonce
                || !verify_auth(&response, fingerprint, key)
            {
                return Err("host authentication response was invalid".into());
            }
            Ok(reverse_file_transfer && response.receive_files)
        }
        Role::Host => {
            let (mut send, mut recv) = connection
                .accept_bi()
                .await
                .map_err(|e| format!("accept authentication stream: {e}"))?;
            let request: Auth = read_framed(&mut recv).await?;
            if request.version != 1
                || request.kind != "auth"
                || request.lease_id != lease_id
                || request.client_id != expected_peer_id
                || !request.peer_nonce.is_empty()
                || !verify_auth(&request, fingerprint, key)
            {
                return Err("source authentication request was invalid".into());
            }
            let mut response =
                build_auth("auth_ok", lease_id, client_id, &request.nonce, fingerprint, key);
            response.receive_files = reverse_file_transfer && request.receive_files;
            write_framed(&mut send, &response).await?;
            let _ = send.finish();
            Ok(response.receive_files)
        }
    }
}

fn build_auth(
    kind: &str,
    lease_id: &str,
    client_id: &str,
    peer_nonce: &str,
    fingerprint: &str,
    key: &[u8; 32],
) -> Auth {
    let mut nonce_bytes = [0u8; 16];
    OsRng.fill_bytes(&mut nonce_bytes);
    let mut message = Auth {
        version: 1,
        kind: kind.to_owned(),
        lease_id: lease_id.to_owned(),
        client_id: client_id.to_owned(),
        nonce: URL_SAFE_NO_PAD.encode(nonce_bytes),
        peer_nonce: peer_nonce.to_owned(),
        proof: String::new(),
        receive_files: false,
    };
    message.proof = URL_SAFE_NO_PAD.encode(auth_mac(&message, fingerprint, key));
    message
}

fn verify_auth(message: &Auth, fingerprint: &str, key: &[u8; 32]) -> bool {
    let expected = auth_mac(message, fingerprint, key);
    URL_SAFE_NO_PAD
        .decode(&message.proof)
        .ok()
        .is_some_and(|actual| bool::from(actual.ct_eq(&expected)))
}

fn auth_mac(message: &Auth, fingerprint: &str, key: &[u8; 32]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap();
    mac.update(
        format!(
            "piulink-auth-v1|{}|{}|{}|{}|{}|{}",
            message.kind,
            message.lease_id,
            message.client_id,
            message.nonce,
            message.peer_nonce,
            fingerprint
        )
        .as_bytes(),
    );
    mac.finalize().into_bytes().to_vec()
}

async fn write_framed(send: &mut quinn::SendStream, value: &Auth) -> Result<(), String> {
    let payload = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if payload.len() > AUTH_MAX {
        return Err("control message is too large".into());
    }
    let len = payload.len() as u16;
    send.write_all(&len.to_be_bytes())
        .await
        .map_err(|e| e.to_string())?;
    send.write_all(&payload).await.map_err(|e| e.to_string())
}

async fn read_framed(recv: &mut quinn::RecvStream) -> Result<Auth, String> {
    let mut header = [0u8; 2];
    recv.read_exact(&mut header)
        .await
        .map_err(|e| e.to_string())?;
    let len = u16::from_be_bytes(header) as usize;
    if !(2..=AUTH_MAX).contains(&len) {
        return Err("invalid control message length".into());
    }
    let mut payload = vec![0u8; len];
    recv.read_exact(&mut payload)
        .await
        .map_err(|e| e.to_string())?;
    serde_json::from_slice(&payload).map_err(|e| e.to_string())
}
