use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hmac::{Hmac, Mac};
use quinn::{
    crypto::rustls::QuicClientConfig,
    udp::{RecvMeta, Transmit},
    AsyncUdpSocket, UdpPoller,
};
use rand::{rngs::OsRng, RngCore};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{
        ring::default_provider, verify_tls12_signature, verify_tls13_signature,
        WebPkiSupportedAlgorithms,
    },
    pki_types::{CertificateDer, ServerName, UnixTime},
    CertificateError, DigitallySignedStruct, Error, SignatureScheme,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{self, IoSliceMut},
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::sync::mpsc;

const AUTH_MAX: usize = 4096;
const ALPN: &[u8] = b"piulink-tunnel-v1";

#[derive(Debug)]
pub(super) struct Socket {
    local: SocketAddr,
    peer: SocketAddr,
    tx: mpsc::Sender<Vec<u8>>,
    rx: Mutex<mpsc::Receiver<Vec<u8>>>,
}

impl Socket {
    pub(super) fn new(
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
        }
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
            // A full tunnel queue behaves like normal UDP loss. Quinn's retransmission
            // recovers without risking unbounded buffers alongside realtime media.
            Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => Ok(()),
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
        for (buf, meta) in bufs.iter_mut().zip(meta) {
            match rx.poll_recv(cx) {
                Poll::Ready(Some(packet)) => {
                    if packet.len() > buf.len() || packet.is_empty() {
                        break;
                    }
                    buf[..packet.len()].copy_from_slice(&packet);
                    *meta = RecvMeta {
                        addr: self.peer,
                        len: packet.len(),
                        stride: packet.len(),
                        ecn: None,
                        dst_ip: Some(self.local.ip()),
                    };
                    received += 1;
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

pub(super) async fn connect(
    socket: Socket,
    fingerprint: &str,
) -> Result<(quinn::Endpoint, quinn::Connection), ()> {
    let peer = socket.peer;
    let mut endpoint = quinn::Endpoint::new_with_abstract_socket(
        quinn::EndpointConfig::default(),
        None,
        Arc::new(socket),
        Arc::new(quinn::TokioRuntime),
    )
    .map_err(|_| ())?;
    let provider = Arc::new(default_provider());
    let verifier = Fingerprint {
        pin: fingerprint.to_owned(),
        algorithms: provider.signature_verification_algorithms,
    };
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| ())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    tls.alpn_protocols = vec![ALPN.to_vec()];
    tls.resumption = rustls::client::Resumption::disabled();
    let crypto = QuicClientConfig::try_from(tls).map_err(|_| ())?;
    let mut client = quinn::ClientConfig::new(Arc::new(crypto));
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_idle_timeout(Some(Duration::from_secs(45).try_into().map_err(|_| ())?))
        .keep_alive_interval(Some(Duration::from_secs(10)))
        .max_concurrent_bidi_streams(64u32.into())
        .max_concurrent_uni_streams(0u32.into());
    client.transport_config(Arc::new(transport));
    endpoint.set_default_client_config(client);
    let connection = endpoint
        .connect(peer, "piulink")
        .map_err(|_| ())?
        .await
        .map_err(|_| ())?;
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
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let actual = format!("{:x}", Sha256::digest(leaf.as_ref()));
        if chain.is_empty() && bool::from(actual.as_bytes().ct_eq(self.pin.as_bytes())) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(Error::InvalidCertificate(CertificateError::UnknownIssuer))
        }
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
    #[serde(default)]
    receive_files: bool,
}

impl Auth {
    fn tag(&self, fingerprint: &str, secret: &[u8; 32]) -> Vec<u8> {
        let input = format!(
            "piulink-auth-v1|{}|{}|{}|{}|{}|{fingerprint}",
            self.kind, self.lease_id, self.client_id, self.nonce, self.peer_nonce,
        );
        let mut mac = Hmac::<Sha256>::new_from_slice(secret).unwrap();
        mac.update(input.as_bytes());
        mac.finalize().into_bytes().to_vec()
    }

    fn verify(&self, fingerprint: &str, secret: &[u8; 32]) -> bool {
        URL_SAFE_NO_PAD
            .decode(&self.proof)
            .ok()
            .is_some_and(|actual| bool::from(actual.ct_eq(&self.tag(fingerprint, secret))))
    }
}

pub(super) async fn authenticate(
    connection: &quinn::Connection,
    lease_id: &str,
    fingerprint: &str,
    secret: &[u8; 32],
) -> Result<bool, ()> {
    let (mut send, mut recv) = connection.open_bi().await.map_err(|_| ())?;
    let mut nonce = [0; 16];
    OsRng.try_fill_bytes(&mut nonce).map_err(|_| ())?;
    let mut request = Auth {
        version: 1,
        kind: "auth".into(),
        lease_id: lease_id.into(),
        client_id: "source".into(),
        nonce: URL_SAFE_NO_PAD.encode(nonce),
        peer_nonce: String::new(),
        proof: String::new(),
        receive_files: true,
    };
    request.proof = URL_SAFE_NO_PAD.encode(request.tag(fingerprint, secret));
    let body = serde_json::to_vec(&request).map_err(|_| ())?;
    send.write_all(&(body.len() as u16).to_be_bytes())
        .await
        .map_err(|_| ())?;
    send.write_all(&body).await.map_err(|_| ())?;
    send.finish().map_err(|_| ())?;
    let mut header = [0; 2];
    recv.read_exact(&mut header).await.map_err(|_| ())?;
    let length = u16::from_be_bytes(header) as usize;
    if !(2..=AUTH_MAX).contains(&length) {
        return Err(());
    }
    let mut body = vec![0; length];
    recv.read_exact(&mut body).await.map_err(|_| ())?;
    let answer: Auth = serde_json::from_slice(&body).map_err(|_| ())?;
    if answer.version != 1
        || answer.kind != "auth_ok"
        || answer.lease_id != lease_id
        || answer.client_id != "host"
        || answer.peer_nonce != request.nonce
        || !answer.verify(fingerprint, secret)
    {
        return Err(());
    }
    Ok(answer.receive_files)
}
