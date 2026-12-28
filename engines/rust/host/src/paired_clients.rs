use anyhow::{ensure, Context, Result};
use rustls::pki_types::CertificateDer;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use uuid::Uuid;

/// Apollo-compatible paired client permission bitmask constants.
#[allow(dead_code)]
pub struct Perm;

#[allow(dead_code)]
impl Perm {
    pub const INPUT_CONTROLLER: u32 = 1 << 0;
    pub const INPUT_TOUCH: u32 = 1 << 1;
    pub const INPUT_PEN: u32 = 1 << 2;
    pub const INPUT_MOUSE: u32 = 1 << 3;
    pub const INPUT_KBD: u32 = 1 << 4;

    pub const CLIPBOARD_SET: u32 = 1 << 8;
    pub const CLIPBOARD_READ: u32 = 1 << 9;
    pub const FILE_UPLOAD: u32 = 1 << 10;
    pub const FILE_DOWNLOAD: u32 = 1 << 11;
    pub const SERVER_CMD: u32 = 1 << 12;

    pub const LIST: u32 = 1 << 16;
    pub const VIEW: u32 = 1 << 17;
    pub const LAUNCH: u32 = 1 << 18;

    pub const PERM_ALL: u32 = Self::INPUT_CONTROLLER
        | Self::INPUT_TOUCH
        | Self::INPUT_PEN
        | Self::INPUT_MOUSE
        | Self::INPUT_KBD
        | Self::CLIPBOARD_SET
        | Self::CLIPBOARD_READ
        | Self::FILE_UPLOAD
        | Self::FILE_DOWNLOAD
        | Self::SERVER_CMD
        | Self::LIST
        | Self::VIEW
        | Self::LAUNCH;
}

pub fn default_perm_all() -> u32 {
    Perm::PERM_ALL
}

fn default_enabled_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedDevice {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub uuid: String,
    #[serde(default)]
    pub cert: String,
    #[serde(default = "default_enabled_true")]
    pub enabled: bool,
    #[serde(default = "default_perm_all")]
    pub perm: u32,
}

#[allow(dead_code)]
impl NamedDevice {
    pub fn has_perm(&self, perm: u32) -> bool {
        (self.perm & perm) == perm
    }
}

pub fn device_perm(device: &Value) -> u32 {
    match device.get("perm") {
        None | Some(Value::Null) => Perm::PERM_ALL,
        Some(Value::Number(value)) => value
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(Perm::PERM_ALL),
        Some(Value::String(value)) => value.parse::<u32>().unwrap_or(Perm::PERM_ALL),
        _ => Perm::PERM_ALL,
    }
}

pub fn has_perm(state: &Value, cert: &[u8], perm: u32) -> Result<bool> {
    let mut allowed = false;
    for device in entries(&state["root"]["named_devices"])? {
        if device_certificate(device)?.as_ref() == cert {
            if !enabled(device) {
                return Ok(false);
            }
            if (device_perm(device) & perm) == perm {
                allowed = true;
            }
        }
    }
    Ok(allowed)
}

pub fn certificate(pem: &[u8]) -> Result<CertificateDer<'static>> {
    let certs = rustls_pemfile::certs(&mut &pem[..]).collect::<std::io::Result<Vec<_>>>()?;
    ensure!(certs.len() == 1, "expected one certificate");
    certs.into_iter().next().context("expected one certificate")
}

pub fn enabled(device: &Value) -> bool {
    match device.get("enabled") {
        None | Some(Value::Bool(true)) => true,
        Some(Value::String(value)) => value == "true" || value == "1",
        Some(Value::Number(value)) => value.as_u64() == Some(1),
        _ => false,
    }
}

// Boost.PropertyTree writes an empty collection as an empty string.
fn entries(value: &Value) -> Result<&[Value]> {
    if value.is_null() || value.as_str() == Some("") {
        Ok(&[])
    } else {
        value
            .as_array()
            .map(Vec::as_slice)
            .context("invalid pairing list")
    }
}

pub fn list(state: &Value) -> Result<Value> {
    let mut clients = Vec::new();
    for device in entries(&state["root"]["named_devices"])? {
        clients.push(json!({
            "name": device["name"].as_str().context("missing pairing name")?,
            "uuid": device["uuid"].as_str().context("missing pairing ID")?,
            "enabled": enabled(device),
            "perm": device_perm(device),
        }));
    }
    Ok(json!({"status": true, "named_certs": clients}))
}

#[allow(dead_code)]
pub fn find_by_uuid(state: &Value, id: &str) -> Result<Option<(String, CertificateDer<'static>)>> {
    for device in entries(&state["root"]["named_devices"])? {
        if device["uuid"]
            .as_str()
            .is_some_and(|uuid| uuid.eq_ignore_ascii_case(id))
        {
            let name = device["name"]
                .as_str()
                .unwrap_or("已配对设备")
                .to_owned();
            let cert = device_certificate(device)?;
            return Ok(Some((name, cert)));
        }
    }
    Ok(None)
}

#[allow(dead_code)]
pub fn name_for_cert(state: &Value, cert: &[u8]) -> Result<Option<String>> {
    for device in entries(&state["root"]["named_devices"])? {
        if device_certificate(device)?.as_ref() == cert {
            return Ok(device["name"].as_str().map(ToOwned::to_owned));
        }
    }
    Ok(None)
}

fn device_certificate(device: &Value) -> Result<CertificateDer<'static>> {
    certificate(
        device["cert"]
            .as_str()
            .context("missing pairing certificate")?
            .as_bytes(),
    )
}

pub fn authorized(state: &Value, cert: &[u8]) -> Result<bool> {
    let mut allowed = false;
    for device in entries(&state["root"]["named_devices"])? {
        if device_certificate(device)?.as_ref() == cert {
            if !enabled(device) {
                return Ok(false);
            }
            allowed = true;
        }
    }
    Ok(allowed)
}

pub enum Change<'a> {
    Enable(&'a str, bool),
    Remove(&'a str),
    Clear,
}

pub struct ChangeResult {
    pub found: bool,
    pub revoked: Vec<CertificateDer<'static>>,
}

pub fn change(state: &mut Value, change: Change<'_>) -> Result<ChangeResult> {
    let field = &mut state["root"]["named_devices"];
    if matches!(change, Change::Clear) {
        let mut revoked = Vec::new();
        let existing = entries(field)?;
        let found = !existing.is_empty();
        for device in existing {
            if enabled(device) {
                if let Some(pem) = device.get("cert").and_then(Value::as_str) {
                    if let Ok(der) = certificate(pem.as_bytes()) {
                        revoked.push(der);
                    }
                }
            }
        }
        *field = json!([]);
        return Ok(ChangeResult { found, revoked });
    }
    if entries(field)?.is_empty() {
        return Ok(ChangeResult {
            found: false,
            revoked: Vec::new(),
        });
    }
    let devices = field.as_array_mut().context("invalid pairing list")?;
    let mut affected = Vec::new();
    let found = match change {
        Change::Enable(uuid, enable) => {
            let Some(device) = devices
                .iter_mut()
                .find(|device| device["uuid"].as_str() == Some(uuid))
            else {
                return Ok(ChangeResult {
                    found: false,
                    revoked: Vec::new(),
                });
            };
            if !enable {
                affected.push(device_certificate(device)?);
            }
            device["enabled"] = json!(enable);
            true
        }
        Change::Remove(uuid) => {
            for device in devices
                .iter()
                .filter(|device| device["uuid"].as_str() == Some(uuid))
            {
                affected.push(device_certificate(device)?);
            }
            devices.retain(|device| device["uuid"].as_str() != Some(uuid));
            !affected.is_empty()
        }
        Change::Clear => unreachable!(),
    };
    let mut revoked = Vec::new();
    for cert in affected {
        if !authorized(state, cert.as_ref())? {
            revoked.push(cert);
        }
    }
    Ok(ChangeResult { found, revoked })
}

pub fn migrate_legacy(state: &mut Value) -> Result<bool> {
    let root = state["root"]
        .as_object()
        .context("invalid pairing profile")?;
    let Some(groups) = root.get("devices") else {
        return Ok(false);
    };
    let groups = entries(groups)?;
    let mut legacy = Vec::new();
    for group in groups {
        for cert in entries(&group["certs"])? {
            let pem = cert.as_str().context("invalid legacy pairing")?;
            let der = certificate(pem.as_bytes())?;
            x509_parser::parse_x509_certificate(der.as_ref())
                .map_err(|_| anyhow::anyhow!("invalid legacy certificate"))?;
            legacy.push((pem, der));
        }
    }
    if legacy.is_empty() {
        return Ok(false);
    }
    let named = entries(&state["root"]["named_devices"])?;
    let mut seen = HashSet::new();
    for device in named {
        let pem = device["cert"]
            .as_str()
            .context("missing pairing certificate")?;
        seen.insert(certificate(pem.as_bytes())?);
    }
    let mut merged = Vec::new();
    for (pem, der) in legacy {
        if seen.insert(der) {
            merged.push(json!({"name": "", "uuid": Uuid::new_v4().to_string(), "cert": pem, "enabled": true}));
        }
    }
    merged.extend_from_slice(named);
    state["root"]["named_devices"] = Value::Array(merged);
    if let Some(groups) = state["root"]["devices"].as_array_mut() {
        for group in groups {
            if group.get("certs").is_some() {
                group["certs"] = json!([]);
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_device_perm_defaults_to_perm_all_for_legacy_json() {
        let legacy_json = json!({
            "name": "iPad Pro",
            "uuid": "11111111-2222-3333-4444-555555555555",
            "cert": "-----BEGIN CERTIFICATE-----\nTEST\n-----END CERTIFICATE-----\n",
            "enabled": true
        });
        let device: NamedDevice = serde_json::from_value(legacy_json.clone()).unwrap();
        assert_eq!(device.perm, Perm::PERM_ALL);
        assert!(device.has_perm(Perm::LAUNCH));
        assert!(device.has_perm(Perm::INPUT_MOUSE | Perm::INPUT_KBD));
        assert!(device.has_perm(Perm::PERM_ALL));
        assert_eq!(device_perm(&legacy_json), Perm::PERM_ALL);

        let view_only_json = json!({
            "name": "Observer",
            "uuid": "66666666-7777-8888-9999-aaaaaaaaaaaa",
            "cert": "-----BEGIN CERTIFICATE-----\nTEST\n-----END CERTIFICATE-----\n",
            "enabled": true,
            "perm": Perm::LIST | Perm::VIEW
        });
        let observer: NamedDevice = serde_json::from_value(view_only_json.clone()).unwrap();
        assert_eq!(observer.perm, Perm::LIST | Perm::VIEW);
        assert!(observer.has_perm(Perm::VIEW));
        assert!(observer.has_perm(Perm::LIST | Perm::VIEW));
        assert!(!observer.has_perm(Perm::LAUNCH));
        assert!(!observer.has_perm(Perm::INPUT_MOUSE));
        assert_eq!(device_perm(&view_only_json), Perm::LIST | Perm::VIEW);
    }
}
