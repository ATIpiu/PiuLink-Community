mod key;
mod registry;

use crate::native_session::{
    identity::{invite_credentials, InviteCredentials},
    DeadlineSocket, StreamAdvertisement,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{
        verify_tls12_signature, verify_tls13_signature,
        WebPkiSupportedAlgorithms,
    },
    pki_types::{CertificateDer, ServerName, UnixTime},
    sign::{CertifiedKey, SingleCertAndKey},
    CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, Error,
    SignatureScheme, StreamOwned,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{cancelled, InviteAccess, PromptBridge};

const FRAME_LIMIT: usize = 4096;
const OWNER_APPROVAL_WAIT_HORIZON: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_PASSWORD_ATTEMPTS: u8 = 3;

pub(crate) fn forget_host(host_id: Option<Uuid>, host_address: Option<&str>) -> Result<(), String> {
    registry::forget(host_id, host_address)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn authorize(
    host: &StreamAdvertisement,
    port: u16,
    invitation: Option<InviteAccess<'_>>,
    label: &str,
    initial_password: Option<&str>,
    prompts: &PromptBridge<'_>,
    cancel: &AtomicBool,
    progress: &dyn Fn(&'static str),
) -> Result<Option<Zeroizing<String>>, String> {
    cancelled(cancel)?;
    let host_id = Uuid::parse_str(&host.host_id).map_err(|_| "主机标识无效。")?;
    if invitation.is_some_and(|invite| invite.host_id != host_id) {
        return Err("邀请与目标电脑不匹配。".into());
    }
    let saved = registry::read(&host_id)?;
    let invite_pin = invitation.and_then(|invite| invite.host_key);
    let pin = match invite_pin.or(saved.as_deref()) {
        Some(pin) => pin.to_owned(),
        None => match advertised_pin(host, port) {
            Ok(pin) => pin,
            Err(_) if !host.device_access => {
                cancelled(cancel)?;
                if crate::native_session::identity::paired_host_fingerprint(&host.host_id).is_err()
                {
                    return Err("对方主机未启用 PiuLink 设备授权（TCP 48011），请升级对方 PiuLink 或开启设备授权后再连接。".into());
                }
                return Ok(None);
            }
            Err(_) => return Err("已找到电脑，但无法联系主机授权服务。请在对方电脑打开 PiuLink，检查 TCP 48011 后重新连接。".into()),
        },
    };
    if !is_fingerprint(&pin) || saved.as_ref().is_some_and(|saved| !same(saved, &pin)) {
        return Err("主机身份已更改。".into());
    }
    let credentials = invite_credentials(&host.host_id, cancel)?;
    if let Some(certificate) = &credentials.pin {
        if !same(&certificate_key(certificate)?, &pin) {
            return Err("主机与原配对证书不匹配。".into());
        }
    }
    if invite_pin.is_none() && saved.is_none() && credentials.pin.is_none() {
        progress("请核对主机身份。");
        let comparison = prompts.ask("compare", label, &pin, "", None, None, cancel, None)?;
        if comparison.decision != "approve" {
            return Err("未确认主机身份。".into());
        }
        progress("正在验证主机授权…");
    }

    let secret = invitation
        .and_then(|invite| invite.secret)
        .map(decode_secret)
        .transpose()?;
    let client = AuthClient::new(&credentials, pin)?;
    let key = key::DeviceKey::open_or_create()?;
    let initial_pwd = initial_password
        .map(str::trim)
        .filter(|v| (1..=128).contains(&v.encode_utf16().count()));
    let mut reply = client.exchange(
        host,
        port,
        &key,
        initial_pwd,
        secret.as_deref().map(Vec::as_slice),
        false,
        cancel,
        progress,
    )?;
    if matches!(
        reply.status.as_str(),
        "Declined"
            | "ProofRejected"
            | "PasswordRequired"
            | "PasswordRejected"
            | "ApprovalTimedOut"
            | "ApprovalInterrupted"
    ) {
        let initial_wrong_passwords =
            if initial_pwd.is_some() && reply.status == "PasswordRejected" {
                1
            } else {
                0
            };
        // When the user explicitly supplied a password that was rejected, avoid
        // popping up an unexpected owner-approval prompt on the host; let them
        // retry the password cleanly instead.
        let request_host_approval = initial_pwd.is_none();
        reply = wait_for_unified_authorization(
            &client,
            host,
            port,
            &key,
            secret.as_deref().map(Vec::as_slice),
            label,
            prompts,
            cancel,
            progress,
            initial_wrong_passwords,
            request_host_approval,
        )?;
    }
    if reply.status == "RouteDisabled" {
        return Err("对方主机未开启远程/公网邀请访问，请在对方 PiuLink 中开启后重试。".into());
    }
    let permit = reply
        .permit
        .ok_or("主机未批准本次连接。请在对方电脑批准，或使用连接密码。")?;
    let peer = reply.peer.ok_or("主机未返回授权证书。")?;
    cancelled(cancel)?;
    registry::remember(
        host,
        Some(label),
        &host_id,
        client.cert.as_ref(),
        peer.as_ref(),
        &client.pin,
        cancel,
    )?;
    Ok(Some(permit))
}

#[allow(clippy::too_many_arguments)]
fn wait_for_unified_authorization(
    client: &AuthClient,
    host: &StreamAdvertisement,
    port: u16,
    key: &key::DeviceKey,
    secret: Option<&[u8]>,
    label: &str,
    prompts: &PromptBridge<'_>,
    cancel: &AtomicBool,
    progress: &dyn Fn(&'static str),
    initial_wrong_passwords: u8,
    request_host_approval: bool,
) -> Result<Authorization, String> {
    enum UnifiedEvent {
        Approval(Result<Authorization, String>),
        Prompt(Result<crate::commands::Answer, String>),
    }
    struct CancelGuard<'a>(&'a AtomicBool, &'a AtomicBool);
    impl Drop for CancelGuard<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
            self.1.store(true, Ordering::Release);
        }
    }

    let approval_cancel = AtomicBool::new(false);
    let prompt_cancel = AtomicBool::new(false);
    let approval_done = AtomicBool::new(false);
    let (event_tx, event_rx) = mpsc::channel::<UnifiedEvent>();

    thread::scope(|scope| {
        let _guard = CancelGuard(&approval_cancel, &prompt_cancel);

        // Background Host owner approval wait (only when no password was explicitly entered).
        if request_host_approval {
            let approval_tx = event_tx.clone();
            let approval_cancel_ref = &approval_cancel;
            let prompt_cancel_ref = &prompt_cancel;
            let approval_done_ref = &approval_done;
            scope.spawn(move || {
                let res = client.exchange(
                    host,
                    port,
                    key,
                    None,
                    secret,
                    true,
                    approval_cancel_ref,
                    &|_| {},
                );
                let is_decisive = matches!(
                    &res,
                    Ok(auth) if matches!(auth.status.as_str(), "Authorized" | "Declined" | "RouteDisabled")
                );
                let _ = approval_tx.send(UnifiedEvent::Approval(res));
                if is_decisive {
                    approval_done_ref.store(true, Ordering::Release);
                    prompt_cancel_ref.store(true, Ordering::Release);
                }
            });
        }

        let spawn_prompt = |status: String| {
            prompt_cancel.store(false, Ordering::Release);
            if approval_done.load(Ordering::Acquire) {
                prompt_cancel.store(true, Ordering::Release);
                return;
            }
            let prompt_tx = event_tx.clone();
            let prompt_cancel_ref = &prompt_cancel;
            let pin_ref = &client.pin;
            scope.spawn(move || {
                let res = prompts.ask(
                    "authorize",
                    label,
                    pin_ref,
                    &status,
                    None,
                    None,
                    prompt_cancel_ref,
                    None,
                );
                let _ = prompt_tx.send(UnifiedEvent::Prompt(res));
            });
        };

        progress(if request_host_approval {
            "正在等待主机确认…"
        } else {
            "密码错误，请重新输入连接密码…"
        });
        let initial_status = if initial_wrong_passwords > 0 {
            format!(
                "PasswordRejected:{}",
                MAX_PASSWORD_ATTEMPTS.saturating_sub(initial_wrong_passwords)
            )
        } else {
            "Waiting".to_owned()
        };
        spawn_prompt(initial_status);

        let mut wrong_passwords: u8 = initial_wrong_passwords;

        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(super::CANCELLED.into());
            }
            match event_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(UnifiedEvent::Approval(res)) => match res {
                    Ok(auth) if auth.status == "Authorized" => {
                        progress("主机已批准连接，正在进入桌面…");
                        return Ok(auth);
                    }
                    Ok(auth) if auth.status == "Declined" => {
                        return Err("主机已拒绝本次连接".into());
                    }
                    Ok(auth) if auth.status == "RouteDisabled" => {
                        return Err(
                            "对方主机未开启远程/公网邀请访问，请在对方 PiuLink 中开启后重试。"
                                .into(),
                        );
                    }
                    _ => {
                        // Keep the unified modal open so the user can still enter the password.
                    }
                },
                Ok(UnifiedEvent::Prompt(Ok(answer))) => match answer.decision {
                    "password" => {
                        let Some(pwd) = answer
                            .password
                            .as_deref()
                            .filter(|v| (1..=128).contains(&v.encode_utf16().count()))
                        else {
                            let status = if wrong_passwords > 0 {
                                format!("PasswordRejected:{}", MAX_PASSWORD_ATTEMPTS - wrong_passwords)
                            } else {
                                "Waiting".to_owned()
                            };
                            spawn_prompt(status);
                            continue;
                        };
                        let pwd_reply = client.exchange(
                            host,
                            port,
                            key,
                            Some(pwd),
                            secret,
                            false,
                            cancel,
                            &|_| {},
                        )?;
                        if pwd_reply.status == "Authorized" {
                            progress("密码验证通过，正在进入桌面…");
                            return Ok(pwd_reply);
                        }
                        if pwd_reply.status == "RouteDisabled" {
                            return Err(
                                "对方主机未开启远程/公网邀请访问，请在对方 PiuLink 中开启后重试。"
                                    .into(),
                            );
                        }
                        wrong_passwords = wrong_passwords.saturating_add(1);
                        if wrong_passwords >= MAX_PASSWORD_ATTEMPTS {
                            return Err("密码连续错误 3 次，已退出本次连接".into());
                        }
                        let remaining = MAX_PASSWORD_ATTEMPTS - wrong_passwords;
                        spawn_prompt(format!("PasswordRejected:{remaining}"));
                    }
                    _ => return Err("已取消本次主机授权。".into()),
                },
                Ok(UnifiedEvent::Prompt(Err(err))) => {
                    if cancel.load(Ordering::Acquire) {
                        return Err(super::CANCELLED.into());
                    }
                    if !prompt_cancel.load(Ordering::Acquire) {
                        return Err(err);
                    }
                    // Prompt was cancelled by the background approval thread; wait for the Approval event.
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("主机授权连接已中断。".into());
                }
            }
        }
    })
}

fn advertised_pin(host: &StreamAdvertisement, port: u16) -> Result<String, String> {
    let mut addr = host.peer;
    addr.set_port(port);
    let mut socket = DeadlineSocket::connect(addr, Instant::now() + Duration::from_secs(2))?;
    let mut bytes = [0; 64];
    socket
        .write_all(&[2])
        .and_then(|()| socket.read_exact(&mut bytes))
        .map_err(|_| "无法读取主机授权指纹。")?;
    String::from_utf8(bytes.to_vec()).map_err(|_| "主机授权指纹无效。".into())
}

struct AuthClient {
    pin: String,
    cert: CertificateDer<'static>,
    config: Arc<ClientConfig>,
}

impl AuthClient {
    fn new(credentials: &InviteCredentials, pin: String) -> Result<Self, String> {
        let certs = rustls_pemfile::certs(&mut credentials.certificate.as_slice())
            .collect::<io::Result<Vec<_>>>()
            .map_err(|_| "本机串流证书无效。")?;
        let cert = certs.first().ok_or("本机串流证书缺失。")?.clone();
        let key = rustls_pemfile::private_key(&mut credentials.private_key.as_slice())
            .map_err(|_| "本机串流密钥无效。")?
            .ok_or("本机串流密钥缺失。")?;
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let peer = Arc::new(KeyPin {
            pin: pin.clone(),
            algorithms: provider.signature_verification_algorithms,
        });
        let key = Arc::new(
            CertifiedKey::from_der(certs, key, &provider)
                .map_err(|_| "本机串流证书与密钥不匹配。")?,
        );
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| "无法配置主机授权加密协议。")?
            .dangerous()
            .with_custom_certificate_verifier(peer)
            .with_client_cert_resolver(Arc::new(SingleCertAndKey::from(key)));
        config.resumption = rustls::client::Resumption::disabled();
        Ok(Self {
            pin,
            cert,
            config: Arc::new(config),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn exchange(
        &self,
        host: &StreamAdvertisement,
        port: u16,
        key: &key::DeviceKey,
        password: Option<&str>,
        invite: Option<&[u8]>,
        explicit_approval: bool,
        cancel: &AtomicBool,
        progress: &dyn Fn(&'static str),
    ) -> Result<Authorization, String> {
        cancelled(cancel)?;
        let mut addr = host.peer;
        addr.set_port(port);
        let socket = DeadlineSocket::connect(addr, Instant::now() + Duration::from_secs(5))
            .map_err(|_| "无法连接主机授权服务。请检查对方电脑的 PiuLink 和 TCP 48011。")?;
        let approval = explicit_approval;
        let deadline = Instant::now() + Duration::from_secs(if approval { 32 } else { 8 });
        let mut socket = socket.with_cancel(Some(cancel));
        socket.set_deadline(deadline);
        socket
            .write_all(&[1])
            .map_err(|_| "无法打开主机授权会话。")?;
        let connection = ClientConnection::new(
            self.config.clone(),
            ServerName::try_from("piulink-device-access").unwrap(),
        )
        .map_err(|_| "无法初始化主机授权会话。")?;
        let mut stream = StreamOwned::new(connection, socket);
        #[derive(Deserialize)]
        struct Challenge {
            nonce: Option<String>,
        }
        let challenge: Challenge =
            read(&mut stream).map_err(|_| "主机授权握手失败，或主机公钥与可信记录不符。")?;
        let Some(nonce) = challenge.nonce else {
            return Ok(Authorization::without_permit("Unavailable"));
        };
        if !is_fingerprint(&nonce) {
            return Err("Host 返回了无效的授权挑战。".into());
        }
        let transcript = format!(
            "piulink-device-access-v1\n{}\n{nonce}\n{}",
            self.pin,
            fingerprint(self.cert.as_ref())
        );
        let invitation = invite.map(|bytes| Zeroizing::new(STANDARD.encode(bytes)));
        let hostname = std::env::var("COMPUTERNAME").ok();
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
        cancelled(cancel)?;
        send(
            &mut stream,
            &Proof {
                key: STANDARD.encode(key.public_key()?),
                signature: STANDARD.encode(key.sign(transcript.as_bytes())?),
                name: hostname.as_deref(),
                password,
                invitation: invitation.as_deref().map(String::as_str),
                request_approval: approval,
                direct_address: invite.is_none(),
            },
        )
        .map_err(|_| "无法发送主机授权证明。")?;
        if approval {
            stream
                .sock
                .set_deadline(Instant::now() + OWNER_APPROVAL_WAIT_HORIZON);
        }
        progress(if approval {
            "正在等对方在 PiuLink 中批准连接…"
        } else {
            "正在验证主机授权…"
        });
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Reply {
            status: String,
            launch_permit: Option<String>,
        }
        let reply: Reply = match read(&mut stream) {
            Err(error) if approval && error.kind() != io::ErrorKind::InvalidData => {
                cancelled(cancel)?;
                return Ok(Authorization::without_permit("ApprovalInterrupted"));
            }
            Err(_) => return Err("主机返回了无效的授权响应。".into()),
            Ok(reply) => reply,
        };
        cancelled(cancel)?;
        if reply.status == "Authorized" {
            let permit = reply
                .launch_permit
                .map(Zeroizing::new)
                .filter(|value| is_fingerprint(value))
                .ok_or("主机返回了无效的启动许可。")?;
            let peer = stream
                .conn
                .peer_certificates()
                .and_then(|certs| certs.first())
                .cloned();
            Ok(Authorization {
                status: reply.status,
                permit: Some(permit),
                peer,
            })
        } else if let Some(leaked) = reply.launch_permit {
            let _permit = Zeroizing::new(leaked);
            Err("主机返回了无效的授权状态。".into())
        } else {
            Ok(Authorization {
                status: reply.status,
                permit: None,
                peer: None,
            })
        }
    }
}

struct Authorization {
    status: String,
    permit: Option<Zeroizing<String>>,
    peer: Option<CertificateDer<'static>>,
}

impl Authorization {
    fn without_permit(status: &str) -> Self {
        Self {
            status: status.into(),
            permit: None,
            peer: None,
        }
    }
}

fn read<T: DeserializeOwned>(stream: &mut impl Read) -> io::Result<T> {
    let mut size = [0; 4];
    stream.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    if !(1..=FRAME_LIMIT).contains(&size) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Zeroizing::new(vec![0; size]);
    stream.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn send(stream: &mut impl Write, proof: &impl Serialize) -> io::Result<()> {
    let bytes = Zeroizing::new(serde_json::to_vec(proof).map_err(|_| io::ErrorKind::InvalidData)?);
    if !(1..=FRAME_LIMIT).contains(&bytes.len()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)?;
    stream.flush()
}

fn same(left: &str, right: &str) -> bool {
    left.as_bytes().ct_eq(right.as_bytes()).into()
}

fn is_fingerprint(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'A'..=b'F'))
}

fn fingerprint(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

fn decode_secret(secret: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    if !(2..=256).contains(&secret.len()) || secret.len() % 2 != 0 {
        return Err("邀请授权数据无效。".into());
    }
    let mut data = Zeroizing::new(Vec::with_capacity(secret.len() / 2));
    for bytes in secret.as_bytes().chunks_exact(2) {
        let pair = std::str::from_utf8(bytes).map_err(|_| "邀请授权数据无效。")?;
        data.push(u8::from_str_radix(pair, 16).map_err(|_| "邀请授权数据无效。")?);
    }
    Ok(data)
}

pub(super) fn certificate_key(certificate: &[u8]) -> Result<String, String> {
    let (rest, certificate) =
        x509_parser::parse_x509_certificate(certificate).map_err(|_| "主机证书的公钥格式无效。")?;
    if !rest.is_empty() || certificate.public_key().raw.is_empty() {
        return Err("主机证书的公钥格式无效。".into());
    }
    Ok(fingerprint(certificate.public_key().raw))
}
#[derive(Debug)]
struct KeyPin {
    pin: String,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for KeyPin {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if certificate_key(certificate.as_ref()).is_ok_and(|observed| same(&observed, &self.pin)) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(Error::InvalidCertificate(CertificateError::UnknownIssuer))
        }
    }
    fn verify_tls12_signature(
        &self,
        payload: &[u8],
        certificate: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(payload, certificate, sig, &self.algorithms)
    }
    fn verify_tls13_signature(
        &self,
        payload: &[u8],
        certificate: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(payload, certificate, sig, &self.algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_access_checks_the_exact_spki_and_rejects_trailing_certificate_data() {
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["localhost".into()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let expected = fingerprint(&rcgen::PublicKeyData::subject_public_key_info(&key));
        assert_eq!(certificate_key(cert.der()).unwrap(), expected);
        let mut malformed = cert.der().to_vec();
        malformed.push(0);
        assert!(certificate_key(&malformed).is_err());
        let verifier = KeyPin {
            pin: expected,
            #[allow(deprecated)]
            algorithms: rustls::crypto::ring::default_provider().signature_verification_algorithms,
        };
        let dns = ServerName::try_from("localhost").unwrap();
        let now = UnixTime::now();
        assert!(verifier
            .verify_server_cert(cert.der(), &[], &dns, &[], now)
            .is_ok());
        let other = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        assert!(verifier
            .verify_server_cert(other.cert.der(), &[], &dns, &[], now)
            .is_err());
    }

    #[test]
    fn device_access_json_frames_use_an_exact_bounded_big_endian_length() {
        let proof =
            serde_json::json!({"requestApproval":true,"directAddress":true,"name":"测试机"});
        let mut bytes = Vec::new();
        send(&mut bytes, &proof).unwrap();
        assert_eq!(&bytes[..4], &((bytes.len() - 4) as u32).to_be_bytes());
        assert_eq!(
            read::<serde_json::Value>(&mut bytes.as_slice()).unwrap(),
            proof
        );
        assert!(read::<serde_json::Value>(&mut &4097u32.to_be_bytes()[..]).is_err());
    }

    #[test]
    fn one_time_access_transmits_a_valid_native_p256_proof_and_receives_the_permit() {
        use rustls::{ServerConfig, ServerConnection};
        use serde_json::json;
        use std::{net::TcpListener, thread};
        let host = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let device = rcgen::generate_simple_self_signed(vec!["client".into()]).unwrap();
        let port = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let socket = port.local_addr().unwrap();
        let advertised = StreamAdvertisement {
            host_id: Uuid::new_v4().to_string(),
            host: "localhost".into(),
            hostname: None,
            peer: socket,
            endpoint_port: 47989,
            device_access: true,
            https_port: None,
            companion_port: socket.port(),
            server_codec_modes: None,
        };
        let pin = certificate_key(host.cert.der()).unwrap();
        let expected_nonce = "AE".repeat(32);
        let expected_permit = "FC".repeat(32);
        let transcript = format!(
            "piulink-device-access-v1\n{pin}\n{expected_nonce}\n{}",
            fingerprint(device.cert.der())
        );
        let private = rustls_pemfile::private_key(&mut host.signing_key.serialize_pem().as_bytes())
            .unwrap()
            .unwrap();
        #[allow(deprecated)]
        let server = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![host.cert.der().clone()], private)
            .unwrap();
        let expected_peer = host.cert.der().clone();
        let credentials = InviteCredentials {
            pin: None,
            certificate: device.cert.pem().into_bytes(),
            private_key: Zeroizing::new(device.signing_key.serialize_pem().into_bytes()),
        };
        let client = AuthClient::new(&credentials, pin).unwrap();
        let cancel = AtomicBool::new(false);
        thread::scope(|scope| {
            let server = scope.spawn(|| {
                let (mut socket, _) = port.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut marker = [0];
                socket.read_exact(&mut marker).unwrap();
                assert_eq!(marker, [1]);
                let mut stream =
                    StreamOwned::new(ServerConnection::new(Arc::new(server)).unwrap(), socket);
                send(&mut stream, &json!({"nonce":expected_nonce})).unwrap();
                let proof: serde_json::Value = read(&mut stream).unwrap();
                assert_eq!(proof["requestApproval"], true);
                assert_eq!(proof["directAddress"], true);
                assert!(proof["password"].is_null());
                assert!(proof["invitation"].is_null());
                let public = STANDARD.decode(proof["key"].as_str().unwrap()).unwrap();
                let signature = STANDARD
                    .decode(proof["signature"].as_str().unwrap())
                    .unwrap();
                assert_eq!(public.len(), 91);
                let point = &public[public.len() - 65..];
                assert_eq!(point[0], 4);
                #[allow(deprecated)]
        let algorithms = rustls::crypto::ring::default_provider().signature_verification_algorithms;
                let (_, verification) = algorithms
                    .mapping
                    .iter()
                    .find(|(scheme, _)| *scheme == SignatureScheme::ECDSA_NISTP256_SHA256)
                    .unwrap();
                assert!(verification.iter().any(|algorithm| algorithm
                    .verify_signature(point, transcript.as_bytes(), &signature)
                    .is_ok()));
                send(
                    &mut stream,
                    &json!({"status":"Authorized","launchPermit":expected_permit}),
                )
                .unwrap();
            });
            key::DeviceKey::with_fixture(|key| {
                let progress = std::cell::Cell::new("");
                let result = client
                    .exchange(&advertised, socket.port(), key, None, None, true, &cancel, &|message| progress.set(message))
                    .unwrap();
                assert_eq!(progress.get(), "正在等对方在 PiuLink 中批准连接…");
                assert_eq!(result.status, "Authorized");
                assert_eq!(result.permit.unwrap().as_str(), expected_permit);
                assert_eq!(result.peer.unwrap(), expected_peer);
            });
            server.join().unwrap();
        });
    }
}
