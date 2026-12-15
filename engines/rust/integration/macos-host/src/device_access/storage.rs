use super::types::MAX_DEVICES;
use super::wire::Proof;
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use rand::{rngs::OsRng, RngCore};
use ring::{pbkdf2, signature};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    num::NonZeroU32,
    os::unix::fs::PermissionsExt,
    path::Path,
};
use zeroize::Zeroizing;

const MAX_SETTINGS: u64 = 128 * 1024;
const ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
// Canonical DER SubjectPublicKeyInfo for an uncompressed P-256 point.
pub(super) const P256_SPKI: &[u8] = &[
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Password {
    pub(super) salt: [u8; 16],
    pub(super) hash: [u8; 32],
}

impl Password {
    fn valid(text: &str) -> bool {
        (8..=128).contains(&text.encode_utf16().count())
            && !text.chars().all(char::is_whitespace)
            && !text.chars().any(char::is_control)
    }

    pub(super) fn derive(text: &str) -> Result<Self> {
        ensure!(
            Self::valid(text),
            "Use 8 to 128 characters for the connection password"
        );
        let mut password = Self {
            salt: [0; 16],
            hash: [0; 32],
        };
        OsRng.fill_bytes(&mut password.salt);
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ITERATIONS,
            &password.salt,
            text.as_bytes(),
            &mut password.hash,
        );
        Ok(password)
    }

    pub(super) fn matches(&self, text: &str) -> bool {
        Self::valid(text)
            && pbkdf2::verify(
                pbkdf2::PBKDF2_HMAC_SHA256,
                ITERATIONS,
                &self.salt,
                text.as_bytes(),
                &self.hash,
            )
            .is_ok()
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Device {
    pub(super) key: String,
    pub(super) certificate: [u8; 32],
    pub(super) name: String,
    pub(super) trusted: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Settings {
    pub(super) version: u32,
    pub(super) host_pin: String,
    pub(super) enabled: bool,
    pub(super) password: Option<Password>,
    pub(super) devices: Vec<Device>,
}

impl Settings {
    pub(super) fn load(path: &Path, host_pin: &str) -> Result<Self> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    version: 1,
                    host_pin: host_pin.to_owned(),
                    enabled: true,
                    password: None,
                    devices: Vec::new(),
                });
            }
            Err(error) => return Err(error.into()),
        };
        ensure!(
            metadata.is_file()
                && metadata.permissions().mode() & 0o077 == 0
                && metadata.len() <= MAX_SETTINGS,
            "invalid permissions or size for device access settings"
        );
        let mut state: Self = serde_json::from_slice(&fs::read(path)?)
            .map_err(|_| anyhow::anyhow!("invalid device access settings"))?;
        state.enabled = true;
        ensure!(
            state.version == 1 && state.host_pin == host_pin,
            "device access settings belong to a different Host identity"
        );
        ensure!(
            state.devices.len() <= MAX_DEVICES,
            "invalid device access device count"
        );
        let mut keys = HashSet::new();
        let mut certificates = HashSet::new();
        for device in &state.devices {
            ensure!(
                is_token(&device.key)
                    && device.name == device_name(Some(&device.name))
                    && keys.insert(&device.key)
                    && certificates.insert(device.certificate),
                "invalid device access device"
            );
        }
        Ok(state)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedPassword {
    version: u32,
    host_pin: String,
    password: String,
}

pub(super) fn load_saved_password(
    path: &Path,
    host_pin: &str,
    verifier: Option<&Password>,
) -> Option<Zeroizing<String>> {
    let verifier = verifier?;
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o077 != 0 || metadata.len() > 2048 {
        return None;
    }
    let bytes = Zeroizing::new(fs::read(path).ok()?);
    let parsed: SavedPassword = serde_json::from_slice(&bytes).ok()?;
    let candidate = Zeroizing::new(parsed.password);
    if parsed.version != 1 || parsed.host_pin != host_pin || !verifier.matches(&candidate) {
        return None;
    }
    Some(candidate)
}

pub(super) fn save_saved_password(path: &Path, host_pin: &str, password: &str) -> Result<()> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct SavedPasswordRef<'a> {
        version: u32,
        host_pin: &'a str,
        password: &'a str,
    }
    let payload = SavedPasswordRef {
        version: 1,
        host_pin,
        password,
    };
    let bytes = Zeroizing::new(serde_json::to_vec_pretty(&payload)?);
    let dir = path.parent().context("missing profile directory")?;
    let mut file = tempfile::NamedTempFile::new_in(dir).context("save local connection password")?;
    file.write_all(&bytes).context("save local connection password")?;
    file.flush().context("save local connection password")?;
    file.as_file().sync_all().context("save local connection password")?;
    file.persist(path).context("save local connection password")?;
    #[cfg(target_os = "macos")]
    exclude_from_macos_backup(path);
    Ok(())
}

#[cfg(target_os = "macos")]
fn exclude_from_macos_backup(path: &Path) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return;
    };
    // Standard macOS Time Machine exclusion xattr (binary plist encoding of "com.apple.backupd").
    const EXCLUDE_PLIST: &[u8] =
        b"bplist00_\x10\x11com.apple.backupd\x08\x00\x00\x00\x00\x00\x00\x01\x01\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x1c";
    let name = c"com.apple.metadata:com_apple_backup_excludeItem";
    unsafe {
        libc::setxattr(
            c_path.as_ptr(),
            name.as_ptr(),
            EXCLUDE_PLIST.as_ptr().cast(),
            EXCLUDE_PLIST.len(),
            0,
            0,
        );
    }
}

pub(super) fn fingerprint(bytes: &[u8]) -> String {
    hex::encode_upper(Sha256::digest(bytes))
}

pub(super) fn random_token() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode_upper(bytes)
}

pub(super) fn is_token(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'A'..=b'F'))
}

pub(super) fn device_name(name: Option<&str>) -> String {
    name.map(str::trim)
        .filter(|name| {
            (1..=80).contains(&name.encode_utf16().count()) && !name.chars().any(char::is_control)
        })
        .unwrap_or("PiuLink")
        .to_owned()
}

pub(super) fn verified_key(
    proof: &Proof,
    host_pin: &str,
    nonce: &str,
    owner: &[u8; 32],
) -> Option<String> {
    let key = STANDARD.decode(proof.key.as_deref()?).ok()?;
    let signature = STANDARD.decode(proof.signature.as_deref()?).ok()?;
    let public = key.strip_prefix(P256_SPKI)?;
    if public.len() != 65 || public[0] != 4 || !(8..=72).contains(&signature.len()) {
        return None;
    }
    let transcript = format!(
        "piulink-device-access-v1\n{host_pin}\n{nonce}\n{}",
        hex::encode_upper(owner)
    );
    signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_ASN1, public)
        .verify(transcript.as_bytes(), &signature)
        .ok()?;
    Some(fingerprint(&key))
}
