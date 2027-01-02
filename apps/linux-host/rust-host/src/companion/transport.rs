use super::MAX_HEADER_BYTES;
use anyhow::{anyhow, Context, Result};
use rustls::client::danger::HandshakeSignatureValid;
use rustls::crypto::CryptoProvider;
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, ServerConfig, ServerConnection, SignatureScheme};
use rustls_pki_types::{CertificateDer, UnixTime};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Custom `rustls` client certificate verifier that requests an optional client
/// certificate, verifies that any presented certificate is valid X.509 DER and
/// proves private-key possession via TLS handshake signature verification, and
/// leaves fingerprint allowlist authorization to the Companion route handler.
#[derive(Debug)]
struct OptionalPinnedClientCertVerifier {
    provider: Arc<CryptoProvider>,
}

impl ClientCertVerifier for OptionalPinnedClientCertVerifier {
    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        false
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        let (rem, _) = x509_parser::parse_x509_certificate(end_entity.as_ref())
            .map_err(|_| rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
        if !rem.is_empty() {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadEncoding,
            ));
        }
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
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
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub(super) fn build_tls_server_config(cert_pem: &str, key_pem: &str) -> Result<Arc<ServerConfig>> {
    let mut cert_reader = std::io::Cursor::new(cert_pem.as_bytes());
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<std::result::Result<Vec<_>, _>>()
        .context("parse Companion server certificate PEM")?;
    if certs.is_empty() {
        return Err(anyhow!("Companion server certificate PEM is empty"));
    }

    let mut key_reader = std::io::Cursor::new(key_pem.as_bytes());
    let key = rustls_pemfile::private_key(&mut key_reader)
        .context("parse Companion server private key PEM")?
        .ok_or_else(|| anyhow!("Companion server private key PEM is empty"))?;

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(OptionalPinnedClientCertVerifier {
        provider: provider.clone(),
    });
    let server_config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("configure TLS protocol versions")?
        .with_client_cert_verifier(verifier)
        .with_single_cert(certs, key)
        .context("configure Companion TLS server certificate")?;
    Ok(Arc::new(server_config))
}

pub(super) struct PrefixedStream<S> {
    prefix: Option<u8>,
    deadline: std::cell::Cell<Option<Instant>>,
    pub(super) inner: S,
}

impl<S> PrefixedStream<S> {
    pub(super) fn new(first_byte: u8, inner: S, deadline: Instant) -> Self {
        Self {
            prefix: Some(first_byte),
            deadline: std::cell::Cell::new(Some(deadline)),
            inner,
        }
    }

    pub(super) fn set_deadline(&self, deadline: Instant) {
        self.deadline.set(Some(deadline));
    }

    pub(super) fn clear_deadline(&self) {
        self.deadline.set(None);
    }
}

impl<S: Read + CompanionIo> Read for PrefixedStream<S> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(byte) = self.prefix.take() {
            buf[0] = byte;
            return Ok(1);
        }
        if let Some(deadline) = self.deadline.get() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::new(
                    ErrorKind::TimedOut,
                    "request deadline exceeded",
                ));
            }
            self.inner.set_read_timeout(Some(remaining))?;
        }
        self.inner.read(buf)
    }
}

impl<S: Write> Write for PrefixedStream<S> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

pub(super) trait CompanionIo: Read + Write {
    fn set_read_timeout(&self, dur: Option<Duration>) -> std::io::Result<()>;

    fn clear_read_deadline(&self) -> std::io::Result<()> {
        Ok(())
    }

    fn set_read_deadline(&self, deadline: Instant) -> std::io::Result<()> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "request deadline exceeded",
            ));
        }
        self.set_read_timeout(Some(remaining))
    }
}

impl CompanionIo for TcpStream {
    fn set_read_timeout(&self, dur: Option<Duration>) -> std::io::Result<()> {
        TcpStream::set_read_timeout(self, dur)
    }
}

impl CompanionIo for rustls::Stream<'_, ServerConnection, PrefixedStream<TcpStream>> {
    fn set_read_timeout(&self, dur: Option<Duration>) -> std::io::Result<()> {
        self.sock.inner.set_read_timeout(dur)
    }

    fn clear_read_deadline(&self) -> std::io::Result<()> {
        self.sock.clear_deadline();
        Ok(())
    }

    fn set_read_deadline(&self, deadline: Instant) -> std::io::Result<()> {
        self.sock.set_deadline(deadline);
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "request deadline exceeded",
            ));
        }
        self.sock.inner.set_read_timeout(Some(remaining))
    }
}

pub(super) fn set_remaining_read_timeout<S: CompanionIo>(
    stream: &S,
    deadline: Instant,
) -> std::io::Result<()> {
    stream.set_read_deadline(deadline)
}

pub(super) fn read_headers_with_deadline<S: CompanionIo>(
    reader: &mut BufReader<&mut S>,
    first_byte: u8,
    deadline: Instant,
) -> std::result::Result<Vec<u8>, (u16, &'static str, &'static str)> {
    let mut header_bytes = Vec::with_capacity(512);
    header_bytes.push(first_byte);

    loop {
        if let Some(pos) = find_header_end(&header_bytes) {
            header_bytes.truncate(pos);
            return Ok(header_bytes);
        }
        if header_bytes.len() >= MAX_HEADER_BYTES {
            return Err((431, "Request Header Fields Too Large", "headers_too_large"));
        }
        if set_remaining_read_timeout(*reader.get_ref(), deadline).is_err() {
            return Err((408, "Request Timeout", "request_timeout"));
        }
        let buf = match reader.fill_buf() {
            Ok([]) => {
                return Err((400, "Bad Request", "malformed_request"));
            }
            Ok(b) => b,
            Err(err) if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                return Err((408, "Request Timeout", "request_timeout"));
            }
            Err(_) => {
                return Err((400, "Bad Request", "malformed_request"));
            }
        };

        let mut consumed = 0;
        let mut found_end = false;
        for &byte in buf {
            header_bytes.push(byte);
            consumed += 1;
            if header_bytes.ends_with(b"\r\n\r\n") {
                found_end = true;
                break;
            }
            if header_bytes.len() >= MAX_HEADER_BYTES {
                reader.consume(consumed);
                return Err((431, "Request Header Fields Too Large", "headers_too_large"));
            }
        }
        reader.consume(consumed);
        if found_end {
            return Ok(header_bytes);
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
}

pub(super) fn read_body_with_deadline<S: CompanionIo>(
    reader: &mut BufReader<&mut S>,
    len: usize,
    deadline: Instant,
) -> std::result::Result<Vec<u8>, (u16, &'static str, &'static str)> {
    let mut body = vec![0u8; len];
    let mut offset = 0;
    while offset < len {
        if set_remaining_read_timeout(*reader.get_ref(), deadline).is_err() {
            return Err((408, "Request Timeout", "request_timeout"));
        }
        match reader.read(&mut body[offset..]) {
            Ok(0) => return Err((400, "Bad Request", "truncated_body")),
            Ok(n) => offset += n,
            Err(err) if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                return Err((408, "Request Timeout", "request_timeout"));
            }
            Err(_) => return Err((400, "Bad Request", "malformed_body")),
        }
    }
    Ok(body)
}

pub(super) fn write_http_json<W: Write>(
    stream: &mut W,
    status: u16,
    reason: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}
