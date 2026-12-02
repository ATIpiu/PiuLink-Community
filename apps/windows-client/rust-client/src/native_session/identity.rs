use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{
        ring::default_provider, verify_tls12_signature, verify_tls13_signature, CryptoProvider,
        WebPkiSupportedAlgorithms,
    },
    pki_types::{CertificateDer, ServerName, UnixTime},
    server::danger::{ClientCertVerified, ClientCertVerifier},
    sign::{CertifiedKey, SingleCertAndKey},
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error, ServerConfig,
    SignatureScheme,
};
use std::sync::Arc;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

pub(super) struct Identity {
    pin: CertificateDer<'static>,
    key: Arc<CertifiedKey>,
    provider: Arc<CryptoProvider>,
}

impl Identity {
    pub fn read(host_id: &str) -> Result<Self, String> {
        let (pin, certificate, secret) = registry::read(host_id)?;
        Self::from_pem(pin, &certificate, &secret)
    }

    fn from_pem(
        pin: CertificateDer<'static>,
        certificate: &[u8],
        secret: &[u8],
    ) -> Result<Self, String> {
        let chain = certificates(certificate).map_err(|_| "已配对的客户端证书无效。")?;
        let private_key = rustls_pemfile::private_key(&mut &secret[..])
            .map_err(|_| "已配对的客户端身份密钥无效。")?
            .ok_or("未找到可用的已配对客户端身份密钥。")?;
        let provider = Arc::new(default_provider());
        let key = CertifiedKey::from_der(chain, private_key, &provider)
            .map_err(|_| "已配对的客户端证书与身份密钥无法使用。")?;
        Ok(Self {
            pin,
            key: Arc::new(key),
            provider,
        })
    }

    pub fn client_cert(&self) -> &[u8] {
        self.key.cert[0].as_ref()
    }

    pub fn client_config(&self) -> Arc<ClientConfig> {
        let verifier = Arc::new(self.verifier());
        let resolver = Arc::new(SingleCertAndKey::from(self.key.clone()));
        let mut config = ClientConfig::builder_with_provider(self.provider.clone())
            .with_safe_default_protocol_versions()
            .expect("ring supports default TLS versions")
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_cert_resolver(resolver);
        config.resumption = rustls::client::Resumption::disabled();
        Arc::new(config)
    }

    pub fn server_config(&self) -> Arc<ServerConfig> {
        let resolver = Arc::new(SingleCertAndKey::from(self.key.clone()));
        let mut config = ServerConfig::builder_with_provider(self.provider.clone())
            .with_safe_default_protocol_versions()
            .expect("ring supports default TLS versions")
            .with_client_cert_verifier(Arc::new(self.verifier()))
            .with_cert_resolver(resolver);
        config.send_tls13_tickets = 0;
        Arc::new(config)
    }

    fn verifier(&self) -> PinVerifier {
        PinVerifier {
            certificate: self.pin.clone(),
            algorithms: self.provider.signature_verification_algorithms,
        }
    }
}

fn certificates(bytes: &[u8]) -> Result<Vec<CertificateDer<'static>>, ()> {
    let chain = rustls_pemfile::certs(&mut &bytes[..])
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ())?;
    if chain.is_empty() {
        Err(())
    } else {
        Ok(chain)
    }
}

#[derive(Debug)]
struct PinVerifier {
    certificate: CertificateDer<'static>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl PinVerifier {
    fn verify_pin(&self, presented: &CertificateDer<'_>) -> Result<(), Error> {
        // The locally paired certificate is the trust anchor. The TLS signature
        // checks below prove that the peer holds its private key.
        if self.certificate.as_ref().ct_eq(presented.as_ref()).into() {
            Ok(())
        } else {
            Err(Error::InvalidCertificate(CertificateError::UnknownIssuer))
        }
    }
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        self.verify_pin(certificate)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

impl ClientCertVerifier for PinVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        self.verify_pin(certificate)?;
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

type StoredIdentity = (CertificateDer<'static>, Vec<u8>, Zeroizing<Vec<u8>>);

#[cfg(windows)]
mod registry {
    use super::*;
    use crate::native_session::pairing::{find_player, portable_player};
    use std::{ffi::OsStr, os::windows::ffi::OsStrExt, ptr, thread, time::Duration};
    use windows_sys::Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_KEY_DELETED, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS,
            WIN32_ERROR,
        },
        System::Registry::{
            RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
            KEY_READ, REG_BINARY, REG_SZ,
        },
    };

    const SETTINGS: &str = r"Software\Moonlight Game Streaming Project\Moonlight";
    const MAX_VALUE_BYTES: u32 = 128 * 1024;

    pub(super) fn read(host_id: &str) -> Result<StoredIdentity, String> {
        if find_player().as_deref().is_some_and(portable_player) {
            return Err("便携 Qt 配置不受当前客户端支持，请使用完整安装包。".into());
        }
        for attempt in 0..3 {
            match read_once(host_id) {
                Err(RegistryError::Status(ERROR_KEY_DELETED)) if attempt < 2 => {
                    thread::sleep(Duration::from_millis(20))
                }
                result => return result.map_err(RegistryError::message),
            }
        }
        unreachable!()
    }

    #[derive(Debug)]
    enum RegistryError {
        Status(WIN32_ERROR),
        Data(&'static str),
    }

    impl RegistryError {
        fn message(self) -> String {
            match self {
                Self::Data(message) => message.into(),
                Self::Status(ERROR_KEY_DELETED) => "本地配对记录正在更新，请重试。".into(),
                Self::Status(code) => format!("读取本地配对记录失败（{code}）。"),
            }
        }
    }

    fn read_once(host_id: &str) -> Result<StoredIdentity, RegistryError> {
        const UNPAIRED: RegistryError =
            RegistryError::Data("该地址未绑定到唯一的已配对 Host，请刷新并重新配对。");
        let settings = Key::open(HKEY_CURRENT_USER, &wide(SETTINGS))?.ok_or(UNPAIRED)?;
        let hosts = match settings.subkey("hostsbackup")? {
            Some(backup) => backup,
            None => settings.subkey("hosts")?.ok_or(UNPAIRED)?,
        };
        let mut pin = None;
        for index in 0.. {
            let Some(name) = hosts.child_name(index)? else {
                break;
            };
            let host =
                Key::open(hosts.0, &name)?.ok_or(RegistryError::Status(ERROR_KEY_DELETED))?;
            let Some(uuid) = host.get("uuid")? else {
                continue;
            };
            if !uuid.eq_ignore_ascii_case(host_id.as_bytes()) {
                continue;
            }
            let Some(pem) = host.get("srvcert")? else {
                continue;
            };
            let pem = unwrap_pem(&pem);
            if pem.is_empty() {
                continue;
            }
            let certificate = certificates(pem)
                .map_err(|_| RegistryError::Data("已配对的 Host 证书无效，请重新配对。"))?
                .remove(0);
            if pin
                .as_ref()
                .is_some_and(|previous| previous != &certificate)
            {
                return Err(RegistryError::Data(
                    "该 Host 存在冲突的证书记录，请清理并重新配对。",
                ));
            }
            pin = Some(certificate);
        }
        let pin = pin.ok_or(UNPAIRED)?;
        let certificate = settings
            .get("certificate")?
            .ok_or(RegistryError::Data("未找到已配对的客户端证书。"))?;
        let secret = settings
            .get("key")?
            .ok_or(RegistryError::Data("未找到已配对设备的身份密钥。"))?;
        Ok((
            pin,
            unwrap_pem(&certificate).to_vec(),
            Zeroizing::new(unwrap_pem(&secret).to_vec()),
        ))
    }

    fn wide(text: &str) -> Vec<u16> {
        OsStr::new(text)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn unwrap_pem(bytes: &[u8]) -> &[u8] {
        bytes
            .strip_prefix(b"@ByteArray(")
            .and_then(|bytes| bytes.strip_suffix(b")"))
            .unwrap_or(bytes)
    }

    struct Key(HKEY);

    impl Key {
        fn open(root: HKEY, path: &[u16]) -> Result<Option<Self>, RegistryError> {
            let mut handle = ptr::null_mut();
            let result = unsafe { RegOpenKeyExW(root, path.as_ptr(), 0, KEY_READ, &mut handle) };
            match result {
                ERROR_SUCCESS => Ok(Some(Self(handle))),
                ERROR_FILE_NOT_FOUND => Ok(None),
                code => Err(RegistryError::Status(code)),
            }
        }

        fn subkey(&self, name: &str) -> Result<Option<Self>, RegistryError> {
            Self::open(self.0, &wide(name))
        }

        fn child_name(&self, index: u32) -> Result<Option<Vec<u16>>, RegistryError> {
            let mut name = [0u16; 256];
            let mut length = name.len() as u32;
            let result = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    name.as_mut_ptr(),
                    &mut length,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            match result {
                ERROR_SUCCESS => Ok(Some(name[..=length as usize].to_vec())),
                ERROR_NO_MORE_ITEMS => Ok(None),
                code => Err(RegistryError::Status(code)),
            }
        }

        fn get(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, RegistryError> {
            let name = wide(name);
            let mut length = 0;
            let mut kind = 0;
            let result = unsafe {
                RegQueryValueExW(
                    self.0,
                    name.as_ptr(),
                    ptr::null(),
                    &mut kind,
                    ptr::null_mut(),
                    &mut length,
                )
            };
            match result {
                ERROR_FILE_NOT_FOUND => return Ok(None),
                ERROR_SUCCESS => {}
                code => return Err(RegistryError::Status(code)),
            }
            if length > MAX_VALUE_BYTES || !matches!(kind, REG_BINARY | REG_SZ) {
                return Err(RegistryError::Data("本地配对记录的格式不受支持。"));
            }
            let mut bytes = Zeroizing::new(vec![0u8; length as usize]);
            let result = unsafe {
                RegQueryValueExW(
                    self.0,
                    name.as_ptr(),
                    ptr::null(),
                    &mut kind,
                    bytes.as_mut_ptr(),
                    &mut length,
                )
            };
            if result != ERROR_SUCCESS {
                return Err(RegistryError::Status(result));
            }
            bytes.truncate(length as usize);
            match kind {
                REG_BINARY => {
                    while bytes.last() == Some(&0) {
                        bytes.pop();
                    }
                    Ok(Some(bytes))
                }
                REG_SZ if bytes.len() % 2 == 0 => {
                    let decoded = char::decode_utf16(
                        bytes
                            .chunks_exact(2)
                            .map(|byte| u16::from_le_bytes([byte[0], byte[1]]))
                            .take_while(|code| *code != 0),
                    )
                    .collect::<Result<String, _>>()
                    .map_err(|_| RegistryError::Data("本地配对记录的文本编码无效。"))?;
                    Ok(Some(Zeroizing::new(decoded.into_bytes())))
                }
                _ => Err(RegistryError::Data("本地配对记录的格式不受支持。")),
            }
        }
    }

    impl Drop for Key {
        fn drop(&mut self) {
            unsafe { RegCloseKey(self.0) };
        }
    }
}

#[cfg(not(windows))]
mod registry {
    use super::*;

    pub(super) fn read(_host_id: &str) -> Result<StoredIdentity, String> {
        Err("本地配对证书读取需要 Windows。".into())
    }
}
