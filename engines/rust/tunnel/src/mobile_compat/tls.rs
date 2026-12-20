use super::{connect_tcp, hex_upper, valid_pin, DeadlineStream};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{
        ring::default_provider, verify_tls12_signature, verify_tls13_signature,
        WebPkiSupportedAlgorithms,
    },
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime},
    CertificateError, ClientConnection, DigitallySignedStruct, Error, SignatureScheme, StreamOwned,
};
use sha2::{Digest, Sha256};
use std::{
    io::{BufReader, Read, Write},
    sync::Arc,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use x509_parser::parse_x509_certificate;

#[derive(Debug)]
struct SpkiPinVerifier {
    expected_spki_upper: String,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for SpkiPinVerifier {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        _chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        const CERT_CLOCK_SKEW_SECS: i64 = 300;
        let Ok((_, parsed)) = parse_x509_certificate(leaf.as_ref()) else {
            return Err(Error::InvalidCertificate(CertificateError::BadEncoding));
        };
        let actual = hex_upper(&Sha256::digest(parsed.public_key().raw));
        if !bool::from(actual.as_bytes().ct_eq(self.expected_spki_upper.as_bytes())) {
            return Err(Error::InvalidCertificate(CertificateError::UnknownIssuer));
        }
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

pub(super) fn load_pem_identity(
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<(CertificateDer<'static>, PrivateKeyDer<'static>), String> {
    let mut cert_reader = BufReader::new(cert_pem);
    let cert = rustls_pemfile::certs(&mut cert_reader)
        .next()
        .transpose()
        .map_err(|_| "invalid streaming identity".to_string())?
        .ok_or_else(|| "invalid streaming identity".to_string())?;
    let mut key_reader = BufReader::new(key_pem);
    let key = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|_| "invalid streaming identity".to_string())?
        .ok_or_else(|| "invalid streaming identity".to_string())?;
    Ok((cert, key))
}

pub(super) fn pinned_tls_config(
    pin: &str,
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<(Arc<rustls::ClientConfig>, Vec<u8>), String> {
    if !valid_pin(pin) {
        return Err("missing verified Host key".into());
    }
    let (cert, key) = load_pem_identity(cert_pem, key_pem)?;
    let cert_der = cert.as_ref().to_vec();
    let provider = Arc::new(default_provider());
    let verifier = SpkiPinVerifier {
        expected_spki_upper: pin.to_owned(),
        algorithms: provider.signature_verification_algorithms,
    };
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|_| "invalid TLS configuration".to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_client_auth_cert(vec![cert], key)
        .map_err(|_| "invalid streaming identity".to_string())?;
    Ok((Arc::new(cfg), cert_der))
}

pub(super) fn pinned_http_call(
    host: &str,
    port: u16,
    pin: &str,
    cert_pem: &[u8],
    key_pem: &[u8],
    path: &str,
    accept: &str,
    payload: Option<&[u8]>,
    timeout: Duration,
    response_limit: usize,
) -> Result<(u16, Vec<u8>), String> {
    if host.is_empty()
        || !host.is_ascii()
        || host.bytes().any(|b| b.is_ascii_control() || b == b' ')
    {
        return Err("invalid Host route".into());
    }
    let (config, _) = pinned_tls_config(pin, cert_pem, key_pem)?;
    let deadline = Instant::now() + timeout;
    let sock = connect_tcp(host, port, deadline.saturating_duration_since(Instant::now()))?;
    let stream = DeadlineStream::new(sock, deadline);
    let conn = ClientConnection::new(config, ServerName::try_from("piulink").unwrap())
        .map_err(|e| e.to_string())?;
    let mut tls = StreamOwned::new(conn, stream);
    let bare_host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    let host_hdr = if bare_host.contains(':') {
        let ip_only = bare_host.split('%').next().unwrap_or(bare_host);
        format!("[{ip_only}]:{port}")
    } else {
        format!("{bare_host}:{port}")
    };
    let method = if payload.is_some() { "POST" } else { "GET" };
    let content = payload.map_or_else(String::new, |body| {
        format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        )
    });
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_hdr}\r\nAccept: {accept}\r\n{content}Connection: close\r\n\r\n"
    );
    tls.write_all(request.as_bytes())
        .map_err(|e| e.to_string())?;
    if let Some(body) = payload {
        tls.write_all(body).map_err(|e| e.to_string())?;
    }
    tls.flush().map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    let parsed = Read::by_ref(&mut tls)
        .take((response_limit + 8193) as u64)
        .read_to_end(&mut raw);
    // Windows and Rust Host use explicit lengths. Some servers close the socket before sending TLS close_notify.
    if let Err(err) = parsed {
        if err.kind() != std::io::ErrorKind::UnexpectedEof {
            return Err(err.to_string());
        }
    }
    decode_desktop_response(&raw, response_limit)
}

pub(super) fn decode_desktop_response(raw: &[u8], response_limit: usize) -> Result<(u16, Vec<u8>), String> {
    let invalid = || "invalid desktop response".to_string();
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut response = httparse::Response::new(&mut headers);
    let header_len = match response.parse(raw) {
        Ok(httparse::Status::Complete(size)) if size <= 8192 => size,
        _ => return Err(invalid()),
    };
    let body = &raw[header_len..];
    let mut content_length = None;
    for header in response.headers {
        if header.name.eq_ignore_ascii_case("Content-Length") {
            let length = std::str::from_utf8(header.value)
                .ok()
                .and_then(|value| value.trim().parse::<usize>().ok())
                .ok_or_else(invalid)?;
            if content_length.replace(length).is_some() {
                return Err(invalid());
            }
        } else if header.name.eq_ignore_ascii_case("Transfer-Encoding") {
            return Err(invalid());
        }
    }
    if Some(body.len()) != content_length || body.len() > response_limit {
        return Err(invalid());
    }
    Ok((response.code.ok_or_else(invalid)?, body.to_vec()))
}
