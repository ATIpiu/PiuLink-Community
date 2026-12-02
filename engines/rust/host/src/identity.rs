use anyhow::{bail, ensure, Context, Result};
use fs2::FileExt;
use rsa::pkcs1::DecodeRsaPrivateKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::RsaPrivateKey;
use rustls::pki_types::CertificateDer;
use rustls::{server::WebPkiClientVerifier, RootCertStore, ServerConfig};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
};
use tempfile::NamedTempFile;
use uuid::Uuid;
use x509_parser::parse_x509_certificate;
use zeroize::Zeroizing;

#[cfg(windows)]
use crate::{admin_credentials, admin_password, windows_credentials::WindowsVault};
pub use crate::paired_clients::certificate;
use crate::paired_clients::{self, enabled, migrate_legacy};

pub struct Identity {
    pub public_pem: Vec<u8>,
    pub signature: Vec<u8>,
    pub signing_key: RsaPrivateKey,
    key_pem: Zeroizing<Vec<u8>>,
    path: PathBuf,
    pub id: String,
    _lock: fs::File,
    writer: std::sync::Mutex<()>,
}

impl Identity {
    pub fn open(dir: &Path) -> Result<Self> {
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("stream-host.lock"))?;
        lock.try_lock_exclusive()
            .context("another Rust Host owns this profile")?;
        let public_pem = fs::read(dir.join("host.pem"))?;
        let cert = certificate(&public_pem)?;
        let (_, x509) = parse_x509_certificate(cert.as_ref())
            .map_err(|_| anyhow::anyhow!("invalid Host certificate"))?;
        let key_pem = Zeroizing::new(fs::read(dir.join("host-key.pem"))?);
        let key_text = std::str::from_utf8(&key_pem)?;
        let signing_key = RsaPrivateKey::from_pkcs8_pem(key_text)
            .or_else(|_| RsaPrivateKey::from_pkcs1_pem(key_text))?;
        let tls_key =
            rustls_pemfile::private_key(&mut &key_pem[..])?.context("missing private key")?;
        rustls::sign::CertifiedKey::from_der(
            vec![cert.clone()],
            tls_key,
            &rustls::crypto::ring::default_provider(),
        )
        .context("Host certificate and key must match")?;
        let path = dir.join("state.json");
        if !path.try_exists()? {
            save(
                &path,
                &json!({"root":{"uniqueid":Uuid::new_v4().to_string(), "named_devices":[]}}),
            )?;
        }
        let state = read_profile(&path)?;
        let id = state
            .pointer("/root/uniqueid")
            .and_then(Value::as_str)
            .context("invalid Host identity")?
            .to_owned();
        Ok(Self {
            public_pem,
            signature: x509.signature_value.data.to_vec(),
            signing_key,
            key_pem,
            path,
            id,
            _lock: lock,
            writer: Default::default(),
        })
    }

    pub fn authorize(&self, pem: &str) -> Result<()> {
        self.authorize_named(pem, "Paired client")
    }
    pub fn authorize_named(&self, pem: &str, name: &str) -> Result<()> {
        self.authorize_with_mode(pem, name, false)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn authorize_device_access(&self, pem: &str, name: &str) -> Result<()> {
        self.authorize_with_mode(pem, name, true)
    }

    fn authorize_with_mode(&self, pem: &str, name: &str, access_only: bool) -> Result<()> {
        let _writer = self.writer.lock().unwrap();
        let der = certificate(pem.as_bytes())?;
        let mut state = read_profile(&self.path)?;
        let devices = &mut state["root"]["named_devices"];
        if devices.is_null() || devices.as_str() == Some("") {
            *devices = json!([]);
        }
        let list = devices.as_array_mut().context("invalid device list")?;
        let mut paired = false;
        let mut promoted = false;
        for d in list.iter_mut() {
            if certificate(
                d["cert"]
                    .as_str()
                    .context("invalid stored certificate")?
                    .as_bytes(),
            )? == der
            {
                ensure!(enabled(d), "device is disabled");
                paired = true;
                if !access_only && device_access_only(d) {
                    d.as_object_mut().unwrap().remove("device_access_only");
                    promoted = true;
                }
            }
        }
        if !paired {
            let mut device = json!({"uuid":Uuid::new_v4().to_string(),"name":name,"cert":pem,"enabled":true});
            if access_only {
                device["device_access_only"] = json!(true);
            }
            list.push(device);
        } else if !promoted {
            return Ok(());
        }
        save(&self.path, &state)
    }

    pub fn admin_tls(&self) -> Result<Arc<ServerConfig>> {
        let key =
            rustls_pemfile::private_key(&mut &self.key_pem[..])?.context("missing private key")?;
        Ok(Arc::new(
            ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![certificate(&self.public_pem)?], key)?,
        ))
    }
    pub fn profile(&self) -> &Path {
        self.path.parent().expect("identity state is stored in a profile")
    }

    pub fn state(&self) -> Result<Value> {
        let _writer = self.writer.lock().unwrap();
        read_profile(&self.path)
    }

    #[cfg(windows)]
    pub fn admin_state(&self, vault: Option<&WindowsVault>) -> Result<Value> {
        let _writer = self.writer.lock().unwrap();
        self.read_admin_state(vault)
    }

    #[cfg(windows)]
    fn read_admin_state(&self, vault: Option<&WindowsVault>) -> Result<Value> {
        let state = read_profile(&self.path)?;
        let vault = vault.map(|item| item as &dyn admin_credentials::Vault);
        admin_credentials::recover(state, vault, |value| save(&self.path, value))
    }

    pub fn authorized(&self, owner: &[u8]) -> Result<bool> {
        paired_clients::authorized(&self.state()?, owner)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn authorized_for_mode(&self, owner: &[u8], access_enabled: bool) -> Result<bool> {
        let state = self.state()?;
        if !paired_clients::authorized(&state, owner)? {
            return Ok(false);
        }
        if access_enabled {
            return Ok(true);
        }
        for device in state["root"]["named_devices"].as_array().into_iter().flatten() {
            if !device_access_only(device)
                && certificate(device["cert"].as_str().context("invalid stored certificate")?.as_bytes())?.as_ref() == owner
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    #[cfg(windows)]
    pub fn change_password(
        &self,
        authenticated: &Value,
        change: &admin_password::Change,
        salt: &str,
        vault: Option<&WindowsVault>,
    ) -> Result<()> {
        let _writer = self.writer.lock().unwrap();
        let mut state = self.read_admin_state(vault)?;
        // The Basic and CSRF checks ran against an earlier snapshot. Refuse
        // a second rotation authenticated with credentials already replaced.
        ensure!(
            admin_password::FIELDS.iter().all(|&field| state[field] == authenticated[field]),
            "Invalid Current Credentials"
        );
        let (username, password) = change.replacement(&state)?;
        let replacement = admin_password::verifier(username, password, salt);
        if let Some(vault) = vault {
            WindowsVault::validate(username, password)?;
            return admin_credentials::rotate(state, &replacement, username, password, vault, |value| {
                save(&self.path, value)
            });
        }
        admin_password::apply(&mut state, &replacement);
        save(&self.path, &state).context("Could not save credentials")
    }

    pub fn change_clients(&self, change: paired_clients::Change<'_>) -> Result<paired_clients::ChangeResult> {
        self.change_clients_with(change, |_| Ok(()))
    }

    pub(crate) fn change_clients_with(
        &self,
        change: paired_clients::Change<'_>,
        before_save: impl FnOnce(&[CertificateDer<'static>]) -> Result<()>,
    ) -> Result<paired_clients::ChangeResult> {
        let _writer = self.writer.lock().unwrap();
        let mut state = read_profile(&self.path)?;
        let result = paired_clients::change(&mut state, change)?;
        if result.found {
            before_save(&result.revoked)?;
            save(&self.path, &state)?;
        }
        Ok(result)
    }

    pub fn tls(&self) -> Result<(Arc<ServerConfig>, Vec<CertificateDer<'static>>)> {
        self.tls_for_mode(true)
    }

    pub(crate) fn tls_for_mode(&self, access_enabled: bool) -> Result<(Arc<ServerConfig>, Vec<CertificateDer<'static>>)> {
        let state = self.state()?;
        let mut trusted = Vec::new();
        let mut disabled = Vec::new();
        for d in state["root"]["named_devices"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let der = certificate(
                d["cert"]
                    .as_str()
                    .context("invalid stored certificate")?
                    .as_bytes(),
            )?;
            if enabled(d) && (access_enabled || !device_access_only(d)) {
                trusted.push(der);
            } else if !enabled(d) {
                disabled.push(der);
            }
        }
        trusted.retain(|d| !disabled.contains(d));
        if trusted.is_empty() {
            bail!("no authorized clients");
        }
        let mut roots = RootCertStore::empty();
        for cert in &trusted {
            roots.add(cert.clone())?;
        }
        let verifier = WebPkiClientVerifier::builder(Arc::new(roots)).build()?;
        let key = rustls_pemfile::private_key(&mut &self.key_pem[..])?.context("missing key")?;
        let tls = ServerConfig::builder()
            .with_client_cert_verifier(verifier)
            .with_single_cert(vec![certificate(&self.public_pem)?], key)?;
        Ok((Arc::new(tls), trusted))
    }
}

fn device_access_only(device: &Value) -> bool {
    device.get("device_access_only").is_some_and(|value| value.as_bool() != Some(false))
}

fn read_profile(path: &Path) -> Result<Value> {
    let mut state: Value = serde_json::from_slice(&fs::read(path)?)?;
    ensure!(
        state["root"]["uniqueid"].is_string(),
        "invalid Host identity"
    );
    if migrate_legacy(&mut state)? {
        save(path, &state)?;
    }
    Ok(state)
}

pub(crate) fn save(path: &Path, value: &Value) -> Result<()> {
    let mut file = NamedTempFile::new_in(path.parent().context("missing profile directory")?)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}
