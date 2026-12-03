use super::{
    child_text,
    identity::{invite_credentials, Identity, InviteCredentials},
    parse_xml, require_success, stream_advertisement, success_root, wire, Endpoint,
    StreamAdvertisement,
};
use rand::{rngs::OsRng, RngCore};
use rsa::{
    pkcs1::DecodeRsaPrivateKey,
    pkcs8::{DecodePrivateKey, DecodePublicKey},
    Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};
use std::{
    net::SocketAddr,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use x509_parser::parse_x509_certificate;
use zeroize::Zeroizing;

#[path = "../../../../../engines/rust/integration/wire/pair_client.rs"]
mod protocol;

const PAIR_TIMEOUT: Duration = Duration::from_secs(65);
const STAGE_TIMEOUT: Duration = Duration::from_secs(5);
const XML_LIMIT: usize = 32 * 1024;
const CANCELLED: &str = "操作已取消。";

pub(crate) enum NativePair {
    Paired,
    Cancelled,
}

pub(crate) fn pair(
    address: &str,
    pin: &str,
    expected_host_key: Option<&str>,
    cancelled: &AtomicBool,
) -> Result<NativePair, String> {
    let operation = || {
        check(cancelled)?;
        validate_pin(pin)?;
        let host = stream_advertisement(address)?;
        check(cancelled)?;
        if host.device_access {
            return Err("此主机使用连接授权。请点击「进入桌面」，根据提示完成授权。".into());
        }
        let local = invite_credentials(&host.host_id, cancelled)?;
        let verified = exchange(&host, pin, &local, expected_host_key, cancelled)?;
        check(cancelled)?;
        crate::stream::remember_paired_host(
            &host,
            verified.title.as_deref(),
            &verified.local_der,
            &verified.peer_der,
            cancelled,
        )?;
        Ok(NativePair::Paired)
    };
    match operation() {
        Err(ref error) if error == CANCELLED || cancelled.load(Ordering::Acquire) => {
            Ok(NativePair::Cancelled)
        }
        result => result,
    }
}

struct Verified {
    title: Option<String>,
    local_der: Vec<u8>,
    peer_der: Vec<u8>,
}

fn exchange(
    advertised: &StreamAdvertisement,
    pin: &str,
    local: &InviteCredentials,
    expected_host_key: Option<&str>,
    cancelled: &AtomicBool,
) -> Result<Verified, String> {
    check(cancelled)?;
    validate_pin(pin)?;
    let local_cert = parse_certificate(&local.certificate)?;
    let local_signer = read_signing_key(&local.private_key)?;
    if RsaPublicKey::from(&local_signer) != local_cert.public_key {
        return Err("本机串流证书和身份密钥不匹配。".into());
    }

    let endpoint = Endpoint {
        host: advertised.host.clone(),
        port: advertised.endpoint_port,
    };
    let id_digest = Sha256::digest(&local_cert.der);
    let client_id = hex_encode(&id_digest[..8]);
    let mut session = Exchange {
        local_certificate: &local.certificate,
        local_private_key: &local.private_key,
        local_cert_sig: &local_cert.signature,
        local_signer,
        expected_host_key,
        prior_pin: local.pin.as_ref().map(AsRef::as_ref),
        peer: advertised.peer,
        endpoint,
        https_port: advertised
            .https_port
            .or_else(|| advertised.endpoint_port.checked_sub(5).filter(|p| *p != 0))
            .ok_or("主机未提供有效的安全配对端口。")?,
        client_id,
        auto_pair_ticket: None,
        remote: None,
        unfinished: false,
        cancelled,
        deadline: Instant::now() + PAIR_TIMEOUT,
    };
    let info = session.request("serverinfo", "", false, STAGE_TIMEOUT)?;
    let xml = parse_xml(&info.body)?;
    let root = success_root(&xml)?;
    if !child_text(root, "uniqueid").is_some_and(|id| id.eq_ignore_ascii_case(&advertised.host_id))
    {
        return Err("配对期间主机标识发生变化，请重新连接。".into());
    }
    let version = child_text(root, "appversion")
        .and_then(|v| v.split('.').next()?.parse::<u32>().ok())
        .ok_or("Host 未公布有效的串流版本。")?;
    let title = child_text(root, "hostname")
        .filter(|name| !name.is_empty() && name.len() <= 255 && !name.chars().any(char::is_control))
        .map(str::to_owned);
    if child_text(root, "PiuLinkAutoPair") == Some("1") {
        session.auto_pair_ticket = child_text(root, "PiuLinkAutoPairTicket")
            .filter(|ticket| !ticket.is_empty() && ticket.len() <= 256)
            .map(|ticket| Zeroizing::new(encode_query(ticket)));
    }
    let status = protocol::pair(version >= 7, pin.as_bytes(), |step, input| {
        session.step(step, input)
    });
    let pairing = match status {
        Ok(protocol::PAIRED) => Ok(()),
        Ok(protocol::WRONG_PIN) => Err("配对 PIN 不正确。".into()),
        Ok(protocol::BUSY) => Err("另一台设备正在配对，请稍后重试。".into()),
        Ok(_) => Err("配对失败。请确认对方已输入本次 PIN。".into()),
        Err(error) => Err(error),
    };
    if let Err(error) = pairing {
        session.abort();
        return Err(error);
    }
    let remote = session
        .remote
        .take()
        .ok_or("Host 未提供经验证的配对证书。")?;
    Ok(Verified {
        title,
        local_der: local_cert.der,
        peer_der: remote.der,
    })
}

fn validate_pin(pin: &str) -> Result<(), String> {
    if pin.len() == 4 && pin.bytes().all(|byte| byte.is_ascii_digit()) {
        Ok(())
    } else {
        Err("配对 PIN 必须是四位数字。".into())
    }
}

fn check(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err(CANCELLED.into())
    } else {
        Ok(())
    }
}

struct PairCertificate {
    der: Vec<u8>,
    signature: Vec<u8>,
    public_key: RsaPublicKey,
    fingerprint: String,
}

fn parse_certificate(pem: &[u8]) -> Result<PairCertificate, String> {
    let invalid = || "串流配对证书格式无效。".to_owned();
    let certificate = rustls_pemfile::certs(&mut &*pem)
        .next()
        .ok_or_else(invalid)?
        .map_err(|_| invalid())?;
    let (rest, parsed) = parse_x509_certificate(certificate.as_ref()).map_err(|_| invalid())?;
    if !rest.is_empty() || parsed.signature_value.data.is_empty() {
        return Err(invalid());
    }
    let spki = parsed.public_key().raw;
    Ok(PairCertificate {
        signature: parsed.signature_value.data.to_vec(),
        public_key: RsaPublicKey::from_public_key_der(spki).map_err(|_| invalid())?,
        fingerprint: format!("{:X}", Sha256::digest(spki)),
        der: certificate.as_ref().to_vec(),
    })
}

fn read_signing_key(pem: &[u8]) -> Result<RsaPrivateKey, String> {
    let invalid = || "本机串流身份密钥无效。".to_owned();
    match rustls_pemfile::private_key(&mut &*pem).map_err(|_| invalid())? {
        Some(PrivateKeyDer::Pkcs1(key)) => {
            RsaPrivateKey::from_pkcs1_der(key.secret_pkcs1_der()).map_err(|_| invalid())
        }
        Some(PrivateKeyDer::Pkcs8(key)) => {
            RsaPrivateKey::from_pkcs8_der(key.secret_pkcs8_der()).map_err(|_| invalid())
        }
        _ => Err(invalid()),
    }
}

struct Exchange<'a> {
    local_certificate: &'a [u8],
    local_private_key: &'a [u8],
    local_cert_sig: &'a [u8],
    local_signer: RsaPrivateKey,
    expected_host_key: Option<&'a str>,
    prior_pin: Option<&'a [u8]>,
    peer: SocketAddr,
    endpoint: Endpoint,
    https_port: u16,
    client_id: String,
    auto_pair_ticket: Option<Zeroizing<String>>,
    remote: Option<PairCertificate>,
    unfinished: bool,
    cancelled: &'a AtomicBool,
    deadline: Instant,
}

impl Exchange<'_> {
    fn step(&mut self, number: i32, input: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
        check(self.cancelled)?;
        let bytes = match number {
            0 => {
                let mut random = Zeroizing::new(vec![0; 48]);
                OsRng
                    .try_fill_bytes(&mut random)
                    .map_err(|_| "无法生成配对所需的随机数据。")?;
                return Ok(random);
            }
            1 => self.start(input)?,
            2 => self.challenge("clientchallenge", input, "challengeresponse")?,
            3 => self.local_cert_sig.to_vec(),
            4 => self.challenge("serverchallengeresp", input, "pairingsecret")?,
            5 => vec![u8::from(self.verify_server_proof(input))],
            6 => self
                .remote
                .as_ref()
                .ok_or("主机证书缺失。")?
                .signature
                .clone(),
            7 => vec![u8::from(self.finish_proof(input)?)],
            8 => {
                self.abort();
                Vec::new()
            }
            9 => {
                let result = self.pair_request("phrase=pairchallenge", true, STAGE_TIMEOUT)?;
                let accepted = result.accepted;
                if accepted {
                    self.unfinished = false;
                }
                vec![u8::from(accepted)]
            }
            _ => return Err("配对步骤无效。".into()),
        };
        Ok(Zeroizing::new(bytes))
    }

    fn start(&mut self, salt: &[u8]) -> Result<Vec<u8>, String> {
        let mut query = Zeroizing::new(format!(
            "phrase=getservercert&salt={}&clientcert={}",
            hex_encode(salt),
            hex_encode(self.local_certificate),
        ));
        if let Some(ticket) = &self.auto_pair_ticket {
            query.push_str("&piulinkautopairticket=");
            query.push_str(ticket);
        }
        let start = self.pair_request(&query, false, PAIR_TIMEOUT)?;
        if !start.accepted {
            return Ok(vec![0]);
        }
        let Some(candidate) = start.plain_cert else {
            return Ok(vec![2]);
        };
        let pem = hex_decode(&candidate)?;
        let remote = parse_certificate(&pem)?;
        if self
            .prior_pin
            .is_some_and(|prior| !bool::from(prior.ct_eq(&remote.der)))
        {
            return Err("主机的证书与已保存的配对记录不符。".into());
        }
        if self.expected_host_key.is_some_and(|expected| {
            !bool::from(expected.as_bytes().ct_eq(remote.fingerprint.as_bytes()))
        }) {
            return Err("主机的证书与邀请中的主机标识不符。".into());
        }
        self.remote = Some(remote);
        self.unfinished = true;
        Ok(vec![1])
    }

    fn challenge(&self, name: &str, data: &[u8], field: &str) -> Result<Vec<u8>, String> {
        let query = Zeroizing::new(format!("{name}={}", hex_encode(data)));
        let reply = self.pair_request(&query, false, STAGE_TIMEOUT)?;
        if !reply.accepted {
            return Ok(Vec::new());
        }
        let value = match field {
            "challengeresponse" => reply.challenge_response,
            "pairingsecret" => reply.pairing_secret,
            _ => None,
        };
        value
            .as_deref()
            .map(|value| hex_decode(value))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    fn verify_server_proof(&self, signed: &[u8]) -> bool {
        let Some(peer) = &self.remote else {
            return false;
        };
        if signed.len() <= 16 {
            return false;
        }
        let (secret, signature) = signed.split_at(16);
        peer.public_key
            .verify(
                Pkcs1v15Sign::new::<Sha256>(),
                &Sha256::digest(secret),
                signature,
            )
            .is_ok()
    }

    fn finish_proof(&self, secret: &[u8]) -> Result<bool, String> {
        let proof = self
            .local_signer
            .sign(Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(secret))
            .map_err(|_| "本机身份无法签署配对证明。")?;
        let mut signed = Zeroizing::new(secret.to_vec());
        signed.extend_from_slice(&proof);
        let query = Zeroizing::new(format!("clientpairingsecret={}", hex_encode(&signed)));
        Ok(self.pair_request(&query, false, STAGE_TIMEOUT)?.accepted)
    }

    fn abort(&mut self) {
        // A failed first request or a busy Host never establishes ownership of
        // a pairing context. Preserve previous pairings on every failed retry.
        if self.unfinished && self.prior_pin.is_none() {
            self.unfinished = false;
            let cleanup = AtomicBool::new(false);
            let _ = self.send(
                "unpair",
                "",
                false,
                Instant::now() + Duration::from_secs(1),
                &cleanup,
            );
        }
    }

    fn pair_request(&self, query: &str, tls: bool, timeout: Duration) -> Result<PairReply, String> {
        let query = Zeroizing::new(format!("devicename=roth&updateState=1&{query}"));
        let response = self.request("pair", &query, tls, timeout)?;
        let xml = parse_xml(&response.body)?;
        let root = success_root(&xml)?;
        Ok(PairReply {
            accepted: child_text(root, "paired") == Some("1"),
            plain_cert: child_text(root, "plaincert").map(str::to_owned),
            challenge_response: child_text(root, "challengeresponse")
                .map(|v| Zeroizing::new(v.to_owned())),
            pairing_secret: child_text(root, "pairingsecret").map(|v| Zeroizing::new(v.to_owned())),
        })
    }

    fn request(
        &self,
        verb: &str,
        query: &str,
        tls: bool,
        timeout: Duration,
    ) -> Result<wire::HttpResponse, String> {
        check(self.cancelled)?;
        let response = self.send(
            verb,
            query,
            tls,
            self.deadline.min(Instant::now() + timeout),
            self.cancelled,
        );
        check(self.cancelled)?;
        let response = response?;
        require_success(&response)?;
        Ok(response)
    }

    fn send(
        &self,
        verb: &str,
        query: &str,
        tls: bool,
        deadline: Instant,
        cancelled: &AtomicBool,
    ) -> Result<wire::HttpResponse, String> {
        let port = if tls {
            self.https_port
        } else {
            self.endpoint.port
        };
        let mut peer = self.peer;
        peer.set_port(port);
        let path = Zeroizing::new(if query.is_empty() {
            format!(
                "/{verb}?uniqueid={}&uuid={}",
                self.client_id,
                Uuid::new_v4().simple()
            )
        } else {
            format!(
                "/{verb}?uniqueid={}&uuid={}&{query}",
                self.client_id,
                Uuid::new_v4().simple()
            )
        });
        let connect_by = deadline.min(Instant::now() + STAGE_TIMEOUT);
        let mut stream =
            wire::DeadlineSocket::connect(peer, connect_by)?.with_cancel(Some(cancelled));
        stream.set_deadline(deadline);
        let authority = self.endpoint.authority(port);
        if !tls {
            return wire::request(&mut stream, &authority, "GET", &path, &[], &[], XML_LIMIT);
        }
        let pinned = self.remote.as_ref().ok_or("缺少主机的配对证书。")?;
        let identity = Identity::from_pem(
            CertificateDer::from(pinned.der.clone()),
            self.local_certificate,
            self.local_private_key,
        )?;
        let connection =
            rustls::ClientConnection::new(identity.client_config(), self.endpoint.server_name()?)
                .map_err(|_| "无法初始化配对的加密连接。")?;
        let mut stream = rustls::StreamOwned::new(connection, stream);
        wire::request(&mut stream, &authority, "GET", &path, &[], &[], XML_LIMIT)
    }
}

struct PairReply {
    accepted: bool,
    plain_cert: Option<String>,
    challenge_response: Option<Zeroizing<String>>,
    pairing_secret: Option<Zeroizing<String>>,
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_decode(value: &str) -> Result<Vec<u8>, String> {
    let invalid = || "Host 返回了无效的配对数据。".to_owned();
    if value.len() % 2 != 0
        || value.len() / 2 > 16_384
        || !value.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(invalid());
    }
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|v| u8::from_str_radix(v, 16).ok())
                .ok_or_else(invalid)
        })
        .collect()
}

fn encode_query(value: &str) -> String {
    value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_transport_rejects_non_hex_and_encodes_opaque_tickets() {
        assert_eq!(hex_decode("00aF").unwrap(), [0, 175]);
        assert!(hex_decode("+1").is_err());
        assert!(hex_decode("abc").is_err());
        assert!(hex_decode("中文").is_err());
        assert_eq!(encode_query("t+/?=& 中"), "t%2B%2F%3F%3D%26%20%E4%B8%AD");
    }

    #[test]
    #[ignore = "run against an isolated Rust Host in Windows Sandbox"]
    fn rust_host_pin_exchange() {
        use crate::native_session::identity::synthetic_credentials;
        let address = std::env::var("PIULINK_PAIR_TEST_ADDR").expect("fixture address");
        let endpoint = Endpoint::parse(&address).unwrap();
        assert_eq!(endpoint.host, "127.0.0.1");
        assert!(endpoint.port >= 49_152);
        let approved =
            Zeroizing::new(std::env::var("PIULINK_PAIR_TEST_CODE").expect("fixture PIN"));
        let wrong = std::env::var_os("PIULINK_PAIR_TEST_WRONG").is_some();
        let pin = if wrong {
            if approved.as_str() != "0000" {
                "0000"
            } else {
                "0001"
            }
        } else {
            approved.as_str()
        };
        let test_cert =
            std::env::var_os("PIULINK_PAIR_TEST_HOST_PEM").expect("fixture public certificate");
        let expected = parse_certificate(&std::fs::read(test_cert).unwrap()).unwrap();
        let host = stream_advertisement(&address).expect("Rust Host ready");
        let cancelled = AtomicBool::new(false);
        if std::env::var_os("PIULINK_PAIR_TEST_PERSIST").is_some() {
            assert!(
                !wrong,
                "the wrong PIN fixture never updates the Windows store"
            );
            assert_eq!(
                std::env::var("USERNAME").as_deref(),
                Ok("WDAGUtilityAccount")
            );
            assert!(std::path::Path::new(r"C:\PiuLinkWindowsClientQA\Input\fixture").is_dir());
            assert!(matches!(
                pair(&address, pin, Some(&expected.fingerprint), &cancelled)
                    .expect("protected Rust PIN pairing in disposable Sandbox"),
                NativePair::Paired
            ));
            let saved =
                invite_credentials(&host.host_id, &cancelled).expect("read paired identity");
            assert_eq!(saved.pin.unwrap().as_ref(), expected.der);
            return;
        }
        let mut local = synthetic_credentials().expect("isolated client identity");
        assert!(local.pin.is_none());
        let observed = exchange(&host, pin, &local, Some(&expected.fingerprint), &cancelled);
        if wrong {
            assert_eq!(observed.err().as_deref(), Some("配对 PIN 不正确。"));
        } else {
            let observed = observed.expect("protected Rust PIN pairing");
            assert_eq!(observed.peer_der, expected.der);
            assert_eq!(
                observed.local_der,
                parse_certificate(&local.certificate).unwrap().der
            );
            local.pin = Some(CertificateDer::from(observed.peer_der));
            let pinned =
                Identity::from_pem(local.pin.unwrap(), &local.certificate, &local.private_key);
            assert!(pinned.is_ok());
        }
    }
}
