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
    future::Future,
    io::{self, IoSliceMut},
    net::SocketAddr,
    pin::Pin,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, RwLock,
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
    params.not_before = now - time::Duration::hours(24);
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
enum TxChannel {
    Fixed(mpsc::Sender<Vec<u8>>),
    Roaming(mpsc::Sender<(Vec<u8>, SocketAddr)>),
}

#[derive(Debug)]
enum RxChannel {
    Fixed(mpsc::Receiver<Vec<u8>>),
    Roaming(mpsc::Receiver<(Vec<u8>, SocketAddr)>),
}

#[derive(Debug)]
pub struct Socket {
    local: SocketAddr,
    peer: Arc<RwLock<SocketAddr>>,
    tx: TxChannel,
    rx: Mutex<RxChannel>,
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
            peer: Arc::new(RwLock::new(peer)),
            tx: TxChannel::Fixed(tx),
            rx: Mutex::new(RxChannel::Fixed(rx)),
            tx_drop_full: AtomicU64::new(0),
            rx_drop_oversized: AtomicU64::new(0),
            rx_drop_empty: AtomicU64::new(0),
            last_drop_log_ms: AtomicU64::new(0),
        }
    }

    pub fn new_roaming(
        local: SocketAddr,
        peer: Arc<RwLock<SocketAddr>>,
        tx: mpsc::Sender<(Vec<u8>, SocketAddr)>,
        rx: mpsc::Receiver<(Vec<u8>, SocketAddr)>,
    ) -> Self {
        Self {
            local,
            peer,
            tx: TxChannel::Roaming(tx),
            rx: Mutex::new(RxChannel::Roaming(rx)),
            tx_drop_full: AtomicU64::new(0),
            rx_drop_oversized: AtomicU64::new(0),
            rx_drop_empty: AtomicU64::new(0),
            last_drop_log_ms: AtomicU64::new(0),
        }
    }

    pub fn current_peer(&self) -> SocketAddr {
        *self.peer.read().unwrap_or_else(|e| e.into_inner())
    }

    fn update_peer(&self, new_peer: SocketAddr) {
        if new_peer.port() == 0 || new_peer.is_ipv4() != self.local.is_ipv4() {
            return;
        }
        let mut guard = self.peer.write().unwrap_or_else(|e| e.into_inner());
        if *guard != new_peer {
            *guard = new_peer;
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

struct ChannelPoller {
    socket: Arc<Socket>,
    waiter: Mutex<Option<Pin<Box<dyn Future<Output = bool> + Send>>>>,
}

impl std::fmt::Debug for ChannelPoller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelPoller").finish()
    }
}

impl UdpPoller for ChannelPoller {
    fn poll_writable(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let Ok(mut waiter_guard) = self.waiter.lock() else {
            return Poll::Ready(Err(io::ErrorKind::NotConnected.into()));
        };
        if waiter_guard.is_none() {
            let (has_cap, is_closed) = match &self.socket.tx {
                TxChannel::Fixed(tx) => (tx.capacity() > 0, tx.is_closed()),
                TxChannel::Roaming(tx) => (tx.capacity() > 0, tx.is_closed()),
            };
            if is_closed {
                return Poll::Ready(Err(io::ErrorKind::NotConnected.into()));
            }
            if has_cap {
                return Poll::Ready(Ok(()));
            }
            let fut: Pin<Box<dyn Future<Output = bool> + Send>> = match &self.socket.tx {
                TxChannel::Fixed(tx) => {
                    let tx = tx.clone();
                    Box::pin(async move { tx.reserve_owned().await.is_ok() })
                }
                TxChannel::Roaming(tx) => {
                    let tx = tx.clone();
                    Box::pin(async move { tx.reserve_owned().await.is_ok() })
                }
            };
            *waiter_guard = Some(fut);
        }
        let fut = waiter_guard.as_mut().expect("waiter initialized");
        match fut.as_mut().poll(cx) {
            Poll::Ready(true) => {
                *waiter_guard = None;
                Poll::Ready(Ok(()))
            }
            Poll::Ready(false) => {
                *waiter_guard = None;
                Poll::Ready(Err(io::ErrorKind::NotConnected.into()))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl AsyncUdpSocket for Socket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(ChannelPoller {
            socket: self,
            waiter: Mutex::new(None),
        })
    }

    fn try_send(&self, transmit: &Transmit<'_>) -> io::Result<()> {
        if transmit.destination.is_ipv4() != self.local.is_ipv4() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        match &self.tx {
            TxChannel::Fixed(tx) => {
                if transmit.destination != self.current_peer() {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                match tx.try_send(transmit.contents.to_vec()) {
                    Ok(()) => Ok(()),
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        let total = self.tx_drop_full.fetch_add(1, Ordering::Relaxed) + 1;
                        if self.should_log_drop() {
                            eprintln!("[piulink-quic] tx queue full (would_block), total={total}");
                        }
                        Err(io::ErrorKind::WouldBlock.into())
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => {
                        Err(io::ErrorKind::NotConnected.into())
                    }
                }
            }
            TxChannel::Roaming(tx) => {
                match tx.try_send((transmit.contents.to_vec(), transmit.destination)) {
                    Ok(()) => {
                        self.update_peer(transmit.destination);
                        Ok(())
                    }
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        let total = self.tx_drop_full.fetch_add(1, Ordering::Relaxed) + 1;
                        if self.should_log_drop() {
                            eprintln!("[piulink-quic] tx queue full (would_block), total={total}");
                        }
                        Err(io::ErrorKind::WouldBlock.into())
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => {
                        Err(io::ErrorKind::NotConnected.into())
                    }
                }
            }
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
            let next = match &mut *rx {
                RxChannel::Fixed(r) => r.poll_recv(cx).map(|opt| opt.map(|p| (p, self.current_peer()))),
                RxChannel::Roaming(r) => r.poll_recv(cx),
            };
            match next {
                Poll::Ready(Some((packet, src))) => {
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
                        addr: src,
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
    let keep_alive = Duration::from_secs(4).min((idle_timeout / 3).max(Duration::from_millis(1)));
    let mut transport = quinn::TransportConfig::default();
    transport
        .congestion_controller_factory(Arc::new(quinn::congestion::BbrConfig::default()))
        .mtu_discovery_config(None)
        .max_idle_timeout(Some(
            idle_timeout
                .try_into()
                .map_err(|_| "invalid QUIC idle timeout".to_string())?,
        ))
        .keep_alive_interval(Some(keep_alive))
        .datagram_receive_buffer_size(None)
        .receive_window(quinn::VarInt::from_u32(8 * 1024 * 1024))
        .stream_receive_window(quinn::VarInt::from_u32(4 * 1024 * 1024))
        .send_window(4 * 1024 * 1024)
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
    let peer = socket.current_peer();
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
pub struct ClockSkewError {
    pub direction: &'static str,
    pub skew_secs: i64,
}

impl std::fmt::Display for ClockSkewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ClockSkew: peer certificate {} by {}s — please synchronize system clock",
            self.direction, self.skew_secs
        )
    }
}

impl std::error::Error for ClockSkewError {}

const DEFAULT_PINNED_CERT_CLOCK_SKEW_SECS: i64 = 86_400;

fn cert_clock_skew_secs() -> i64 {
    std::env::var("PIULINK_CERT_CLOCK_SKEW_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .map(|v| v.clamp(60, 7 * 86_400))
        .unwrap_or(DEFAULT_PINNED_CERT_CLOCK_SKEW_SECS)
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
        let clock_skew_secs = cert_clock_skew_secs();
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
        if now_secs < not_before.saturating_sub(clock_skew_secs) {
            return Err(Error::InvalidCertificate(CertificateError::Other(
                rustls::OtherError(Arc::new(ClockSkewError {
                    direction: "not valid yet",
                    skew_secs: not_before.saturating_sub(now_secs),
                })),
            )));
        }
        if now_secs > not_after.saturating_add(clock_skew_secs) {
            return Err(Error::InvalidCertificate(CertificateError::Other(
                rustls::OtherError(Arc::new(ClockSkewError {
                    direction: "expired",
                    skew_secs: now_secs.saturating_sub(not_after),
                })),
            )));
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{RawWaker, RawWakerVTable, Waker};

    fn noop_waker() -> Waker {
        fn clone(_: *const ()) -> RawWaker {
            RawWaker::new(std::ptr::null(), &VTABLE)
        }
        fn noop(_: *const ()) {}
        static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
        unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) }
    }

    #[test]
    fn fingerprint_verifier_tolerates_timezone_clock_skew_for_pinned_cert() {
        let ephemeral = generate_ephemeral_cert().expect("generate ephemeral cert");
        let verifier = Fingerprint {
            pin: ephemeral.fingerprint.clone(),
            algorithms: default_provider().signature_verification_algorithms,
        };
        let server_name = ServerName::try_from("piulink.local").unwrap();
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();

        // Simulate dual-boot 8h behind and 8h ahead clocks: both must pass for pinned cert.
        let behind_8h = UnixTime::since_unix_epoch(Duration::from_secs(now_secs.saturating_sub(8 * 3600)));
        assert!(verifier
            .verify_server_cert(&ephemeral.cert, &[], &server_name, &[], behind_8h)
            .is_ok());
        let ahead_8h = UnixTime::since_unix_epoch(Duration::from_secs(now_secs + 8 * 3600));
        assert!(verifier
            .verify_server_cert(&ephemeral.cert, &[], &server_name, &[], ahead_8h)
            .is_ok());

        // Extreme clock skew (> 48h ahead) is still rejected with ClockSkewError.
        let ahead_48h = UnixTime::since_unix_epoch(Duration::from_secs(now_secs + 48 * 3600));
        assert!(verifier
            .verify_server_cert(&ephemeral.cert, &[], &server_name, &[], ahead_48h)
            .is_err());
    }

    #[tokio::test]
    async fn poller_blocks_when_tx_queue_is_full_and_wakes_on_drain() {
        let local: SocketAddr = "127.0.0.1:40001".parse().unwrap();
        let peer: SocketAddr = "127.0.0.1:40002".parse().unwrap();
        let (tx, mut rx_out) = mpsc::channel(1);
        let (_tx_in, rx) = mpsc::channel(1);
        let sock = Arc::new(Socket::new(local, peer, tx, rx));
        let mut poller = sock.clone().create_io_poller();

        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);
        assert!(matches!(poller.as_mut().poll_writable(&mut cx), Poll::Ready(Ok(()))));

        let transmit = Transmit {
            destination: peer,
            ecn: None,
            contents: b"pkt-1",
            segment_size: None,
            src_ip: None,
        };
        sock.try_send(&transmit).expect("first send fills queue");
        assert_eq!(
            sock.try_send(&transmit).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        // Must return Pending (no 100% CPU busy spin) while full.
        assert!(matches!(poller.as_mut().poll_writable(&mut cx), Poll::Pending));

        // Draining one packet frees capacity so poll_writable transitions back to Ready.
        let _ = rx_out.recv().await.unwrap();
        assert!(matches!(poller.as_mut().poll_writable(&mut cx), Poll::Ready(Ok(()))));
    }

    #[tokio::test]
    async fn roaming_socket_accepts_and_migrates_peer_address() {
        let local: SocketAddr = "127.0.0.1:41001".parse().unwrap();
        let initial_peer: SocketAddr = "203.0.113.10:50000".parse().unwrap();
        let migrated_peer: SocketAddr = "203.0.113.10:50099".parse().unwrap();
        let peer_lock = Arc::new(RwLock::new(initial_peer));
        let (tx, mut rx_out) = mpsc::channel(4);
        let (tx_in, rx) = mpsc::channel(4);
        let sock = Arc::new(Socket::new_roaming(local, peer_lock.clone(), tx, rx));

        // Inbound packet from migrated NAT port must surface its actual source addr to quinn.
        tx_in.send((b"quic-migrated".to_vec(), migrated_peer)).await.unwrap();
        let mut buf = [0u8; 64];
        let mut bufs = [IoSliceMut::new(&mut buf)];
        let mut meta = [RecvMeta::default()];
        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);
        match sock.poll_recv(&mut cx, &mut bufs, &mut meta) {
            Poll::Ready(Ok(1)) => {
                assert_eq!(meta[0].addr, migrated_peer);
                assert_eq!(&buf[..meta[0].len], b"quic-migrated");
            }
            other => panic!("expected 1 packet, got {other:?}"),
        }

        // Outbound transmit to migrated_peer succeeds and updates shared peer handle.
        let transmit = Transmit {
            destination: migrated_peer,
            ecn: None,
            contents: b"quic-path-response",
            segment_size: None,
            src_ip: None,
        };
        sock.try_send(&transmit).expect("roaming send should succeed");
        assert_eq!(sock.current_peer(), migrated_peer);
        assert_eq!(*peer_lock.read().unwrap(), migrated_peer);
        let (sent_bytes, sent_dst) = rx_out.recv().await.unwrap();
        assert_eq!(sent_bytes, b"quic-path-response");
        assert_eq!(sent_dst, migrated_peer);
    }
}
