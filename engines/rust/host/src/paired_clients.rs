use anyhow::{ensure, Context, Result};
use rustls::pki_types::CertificateDer;
use serde_json::{json, Value};
use std::collections::HashSet;
use uuid::Uuid;

pub fn certificate(pem: &[u8]) -> Result<CertificateDer<'static>> {
    let certs = rustls_pemfile::certs(&mut &pem[..]).collect::<std::io::Result<Vec<_>>>()?;
    ensure!(certs.len() == 1, "expected one certificate");
    Ok(certs.into_iter().next().unwrap())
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
        }));
    }
    Ok(json!({"status": true, "named_certs": clients}))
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
    for group in state["root"]["devices"].as_array_mut().unwrap() {
        if group.get("certs").is_some() {
            group["certs"] = json!([]);
        }
    }
    Ok(true)
}
