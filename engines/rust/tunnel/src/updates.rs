use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use flate2::{read::GzDecoder, write::GzEncoder, Compression};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair as _, UnparsedPublicKey, ED25519},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use ureq::{config::RedirectAuthHeaders, Agent};

const OFFICIAL: &str = "https://piulink.atipiu.org:8443/updates/";
const RAW: &str = "https://raw.githubusercontent.com/ATIpiu/PiuLink-Community/main/updates/";
const RELEASE: &str = "https://github.com/ATIpiu/PiuLink-Community/releases/download/";
const CDN: &str = "https://gh-proxy.org/";
const MAX_SIZE: u64 = 1 << 30;
const MIN_BLOCK: usize = 16 << 10;
const MAX_BLOCK: usize = 256 << 10;
const CATALOG_SIGNATURE_DOMAIN: &[u8] = b"piulink-update-catalog-v1\n";

/// Offline Ed25519 public key used to verify `updates/channels.json.sig`.
pub const CATALOG_SIGNING_PUBLIC_KEY_HEX: &str =
    "28efaf4b602229c16a1396184a14a0dbfd0c4913301260020cf6d3796bb987c1";

fn decode_hex_exact<const N: usize>(text: &str) -> Result<[u8; N], String> {
    let trimmed = text.trim();
    if trimmed.len() != N * 2 {
        return Err("invalid hex length".into());
    }
    let bytes = trimmed.as_bytes();
    let mut out = [0u8; N];
    for i in 0..N {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, String> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err("invalid hex character".into()),
    }
}

fn catalog_signing_message(catalog_bytes: &[u8]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(CATALOG_SIGNATURE_DOMAIN.len() + catalog_bytes.len());
    msg.extend_from_slice(CATALOG_SIGNATURE_DOMAIN);
    msg.extend_from_slice(catalog_bytes);
    msg
}

pub fn generate_signing_keypair() -> Result<(Vec<u8>, [u8; 32]), String> {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
        .map_err(|_| "failed to generate Ed25519 keypair".to_string())?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
        .map_err(|_| "failed to parse generated Ed25519 keypair".to_string())?;
    let pub_bytes: [u8; 32] = pair
        .public_key()
        .as_ref()
        .try_into()
        .map_err(|_| "unexpected Ed25519 public key length".to_string())?;
    Ok((pkcs8.as_ref().to_vec(), pub_bytes))
}

pub fn decode_pkcs8_key_material(raw: &[u8]) -> Result<Vec<u8>, String> {
    if Ed25519KeyPair::from_pkcs8(raw).is_ok() {
        return Ok(raw.to_vec());
    }
    let text = std::str::from_utf8(raw).map_err(|_| "invalid signing key encoding".to_string())?;
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if let Ok(decoded) = BASE64_STANDARD.decode(compact.as_bytes()) {
        if Ed25519KeyPair::from_pkcs8(&decoded).is_ok() {
            return Ok(decoded);
        }
    }
    Err("invalid Ed25519 PKCS#8 private key".into())
}

pub fn sign_catalog_bytes(catalog_bytes: &[u8], pkcs8_key: &[u8]) -> Result<String, String> {
    let key_der = decode_pkcs8_key_material(pkcs8_key)?;
    let pair = Ed25519KeyPair::from_pkcs8(&key_der)
        .map_err(|_| "invalid Ed25519 PKCS#8 private key".to_string())?;
    let msg = catalog_signing_message(catalog_bytes);
    let sig = pair.sign(&msg);
    Ok(hex_lower(sig.as_ref()))
}

pub fn verify_catalog_signature_with_key(
    catalog_bytes: &[u8],
    sig_bytes: &[u8],
    public_key: &[u8; 32],
) -> Result<(), String> {
    let sig_text =
        std::str::from_utf8(sig_bytes).map_err(|_| "invalid catalog signature encoding".to_string())?;
    let sig = decode_hex_exact::<64>(sig_text)
        .map_err(|_| "invalid catalog signature format".to_string())?;
    let msg = catalog_signing_message(catalog_bytes);
    UnparsedPublicKey::new(&ED25519, public_key)
        .verify(&msg, &sig)
        .map_err(|_| "update catalog signature verification failed".to_string())
}

pub fn verify_catalog_signature(catalog_bytes: &[u8], sig_bytes: &[u8]) -> Result<(), String> {
    let public_key = decode_hex_exact::<32>(CATALOG_SIGNING_PUBLIC_KEY_HEX)
        .map_err(|_| "invalid built-in catalog public key".to_string())?;
    verify_catalog_signature_with_key(catalog_bytes, sig_bytes, &public_key)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Block {
    #[serde(rename = "n")]
    pub size: usize,
    #[serde(rename = "h")]
    pub hash: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub version: String,
    pub tag: String,
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
    pub map_sha256: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cdn_url: String,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub epoch: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub min_compatible_protocol_version: String,
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ChannelWatermark {
    epoch: u64,
    version: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateResult {
    pub path: String,
    pub downloaded: u64,
    pub reused: u64,
}

fn gear_table() -> [u64; 256] {
    let mut table = [0u64; 256];
    let mut x = 0x6a09_e667_f3bc_c909u64;
    for slot in &mut table {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *slot = x;
    }
    table
}

pub fn scan_blocks<R: Read>(reader: R, mut visit: impl FnMut(u64, Block) -> io::Result<()>) -> io::Result<()> {
    let gear = gear_table();
    let mut input = BufReader::with_capacity(128 << 10, reader);
    let mut chunk = [0u8; 64 << 10];
    let mut buf = Vec::with_capacity(MAX_BLOCK);
    let mut offset = 0u64;
    let mut roll = 0u64;

    loop {
        let n = input.read(&mut chunk)?;
        if n == 0 {
            if !buf.is_empty() {
                let hash = hex_lower(&Sha256::digest(&buf));
                let len = buf.len();
                visit(offset, Block { size: len, hash })?;
            }
            return Ok(());
        }
        for &b in &chunk[..n] {
            buf.push(b);
            roll = roll.wrapping_shl(1).wrapping_add(gear[b as usize]);
            if buf.len() < MAX_BLOCK && (buf.len() < MIN_BLOCK || (roll & 0xffff) != 0) {
                continue;
            }
            let hash = hex_lower(&Sha256::digest(&buf));
            let len = buf.len();
            visit(offset, Block { size: len, hash })?;
            offset += len as u64;
            buf.clear();
            roll = 0;
        }
    }
}

pub fn map_reader<R: Read>(reader: R) -> io::Result<Vec<Block>> {
    let mut blocks = Vec::new();
    scan_blocks(reader, |_, block| {
        blocks.push(block);
        Ok(())
    })?;
    Ok(blocks)
}

pub fn write_compressed_map(blocks: &[Block], map_dir: &Path) -> io::Result<String> {
    fs::create_dir_all(map_dir)?;
    let mut gz_bytes = Vec::new();
    {
        let mut gz = GzEncoder::new(&mut gz_bytes, Compression::default());
        serde_json::to_writer(&mut gz, blocks).map_err(io::Error::other)?;
        gz.write_all(b"\n")?;
        gz.finish()?;
    }
    let digest = hex_lower(&Sha256::digest(&gz_bytes));
    let target = map_dir.join(format!("{digest}.gz"));
    let tmp = map_dir.join(format!(".map-{}.tmp", uuid::Uuid::new_v4().simple()));
    fs::write(&tmp, &gz_bytes)?;
    fs::rename(&tmp, &target)?;
    Ok(digest)
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn safe_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 151
        && bytes[0].is_ascii_alphanumeric()
        && !name.ends_with('.')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn parse_version(s: &str) -> Option<[u32; 3]> {
    let mut parts = s.split('.');
    let a = parse_u32_strict(parts.next()?)?;
    let b = parse_u32_strict(parts.next()?)?;
    let c = parse_u32_strict(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some([a, b, c])
}

fn parse_u32_strict(part: &str) -> Option<u32> {
    let n: u32 = part.parse().ok()?;
    (n.to_string() == part).then_some(n)
}

#[derive(Clone, Copy)]
enum UpdateOrigin {
    Official,
    Github,
    Cdn,
}

fn origin_for_url(address: &str) -> UpdateOrigin {
    if address.starts_with(OFFICIAL) {
        UpdateOrigin::Official
    } else if address.starts_with(CDN) {
        UpdateOrigin::Cdn
    } else {
        UpdateOrigin::Github
    }
}

fn github_authority(authority: &str) -> bool {
    authority == "github.com"
        || (authority.ends_with(".githubusercontent.com")
            && authority.len() > ".githubusercontent.com".len()
            && !authority.contains(':'))
}

fn allowed_update_uri(uri: &ureq::http::Uri, origin: UpdateOrigin) -> bool {
    if uri.scheme_str() != Some("https") {
        return false;
    }
    let Some(authority) = uri.authority() else {
        return false;
    };
    let auth = authority.as_str();
    if auth.contains('@') {
        return false;
    }
    match origin {
        UpdateOrigin::Official => auth == "piulink.atipiu.org:8443",
        UpdateOrigin::Cdn => auth == "gh-proxy.org" || github_authority(auth),
        UpdateOrigin::Github => github_authority(auth),
    }
}

fn http_agent(timeout: Duration) -> Agent {
    let config = Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(timeout))
        .timeout_recv_response(Some(Duration::from_secs(15).min(timeout)))
        .timeout_recv_body(Some(Duration::from_secs(30).min(timeout)))
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .redirect_auth_headers(RedirectAuthHeaders::Never)
        .build();
    config.into()
}

fn get_with_allowed_redirects(
    agent: &Agent,
    address: &str,
    range: Option<&str>,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    let origin = origin_for_url(address);
    let mut uri: ureq::http::Uri = address
        .parse()
        .map_err(|_| "invalid update URL".to_string())?;
    for _ in 0..7 {
        if !allowed_update_uri(&uri, origin) {
            return Err("update redirect target outside allowed origin".into());
        }
        let mut req = agent.get(uri.clone()).header("Accept-Encoding", "identity");
        if let Some(range_hdr) = range {
            req = req.header("Range", range_hdr);
        }
        let resp = req
            .call()
            .map_err(|e| format!("update request failed: {e}"))?;
        if !matches!(resp.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Ok(resp);
        }
        let location = resp
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| "update server redirect missing Location".to_string())?;
        uri = if location.starts_with('/') && !location.starts_with("//") {
            let auth = uri
                .authority()
                .ok_or_else(|| "invalid update redirect authority".to_string())?;
            format!("https://{auth}{location}")
                .parse()
                .map_err(|_| "invalid update redirect URL".to_string())?
        } else {
            location
                .parse()
                .map_err(|_| "invalid update redirect URL".to_string())?
        };
    }
    Err("update server exceeded redirect limit".into())
}

fn read_url(address: &str, limit: usize) -> Result<Vec<u8>, String> {
    let agent = http_agent(Duration::from_secs(12));
    let mut resp = get_with_allowed_redirects(&agent, address, None)?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("update server HTTP {status}"));
    }
    let mut body = Vec::new();
    resp.body_mut()
        .as_reader()
        .take((limit + 1) as u64)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    if body.len() > limit {
        return Err("release metadata too large".into());
    }
    Ok(body)
}

fn release_path(origin: &str, r: &Release) -> String {
    format!("{origin}{}/{}", r.tag, r.name)
}

fn channel_extension_allowed(channel: &str, name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if channel.starts_with("mac-") {
        lower.ends_with(".dmg") || lower.ends_with(".zip")
    } else if channel == "ios-client" {
        lower.ends_with(".ipa")
    } else if channel.starts_with("win-") {
        lower.ends_with(".exe") || lower.ends_with(".msi")
    } else if channel.starts_with("linux-") {
        lower.ends_with(".deb") || lower.ends_with(".appimage") || lower.ends_with(".tar.gz")
    } else if channel.starts_with("android-") {
        lower.ends_with(".apk")
    } else if channel.starts_with("harmony-") {
        lower.ends_with(".hap")
    } else {
        false
    }
}

fn channel_tag_allowed(channel: &str, tag: &str, version: &str) -> bool {
    let ver = version.trim_start_matches('v');
    if tag == format!("v{ver}") {
        return true;
    }
    if channel.ends_with("-assist") {
        return tag == format!("assist-{ver}");
    }
    if channel.starts_with("win-") {
        tag == format!("windows-{ver}")
    } else if channel.starts_with("android-") {
        tag == format!("android-{ver}")
    } else if channel.starts_with("mac-") {
        tag == format!("macos-{ver}") || tag == format!("mac-{ver}")
    } else if channel.starts_with("ios-") {
        tag == format!("ios-{ver}")
    } else if channel.starts_with("harmony-") {
        tag == format!("harmony-{ver}")
    } else if channel.starts_with("linux-host") {
        tag == format!("linux-host-{ver}") || tag == format!("linux-{ver}")
    } else if channel == "linux-suite" {
        tag == format!("linux-suite-{ver}")
            || tag == format!("linux-{ver}")
            || parse_version(ver).is_some_and(|expected| {
                tag.strip_prefix("linux-client-")
                    .and_then(parse_version)
                    == Some(expected)
            })
    } else if channel.starts_with("linux-") {
        tag == format!("linux-client-{ver}") || tag == format!("linux-{ver}")
    } else {
        false
    }
}

#[cfg(target_os = "macos")]
fn apply_macos_quarantine(path: &Path) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return;
    };
    let name = c"com.apple.quarantine";
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let value = format!("0081;{now:08x};PiuLink;");
    unsafe {
        libc::setxattr(
            c_path.as_ptr(),
            name.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            0,
        );
    }
}

fn check_catalog(
    origin: &str,
    channel: &str,
    installed: [u32; 3],
    watermark: Option<&ChannelWatermark>,
) -> Result<Option<Release>, String> {
    let data = read_url(&format!("{origin}channels.json"), 256 << 10)?;
    let sig = read_url(&format!("{origin}channels.json.sig"), 256)?;
    verify_catalog_signature(&data, &sig)?;
    check_catalog_bytes_with_watermark(&data, channel, installed, watermark)
}

/// Apply the same signature, channel rules and persisted rollback policy to
/// metadata fetched through Android's system proxy and DNS configuration.
pub fn verify_external_catalog(
    data: &[u8],
    signature: &[u8],
    channel: &str,
    installed: &str,
    cache: &Path,
) -> Result<Option<Release>, String> {
    if !cache.is_absolute() || !safe_name(channel) || !channel.starts_with("android-") {
        return Err("invalid Android update directory or channel".into());
    }
    verify_catalog_signature(data, signature)?;
    let installed = parse_version(installed.trim().trim_start_matches(['v', 'V']))
        .ok_or_else(|| "invalid installed version".to_string())?;
    let watermark = load_channel_watermark(&cache.join(channel))?;
    check_catalog_bytes_with_watermark(data, channel, installed, watermark.as_ref())
}

/// Accept only the full package bound to the confirmed, freshly verified catalog.
pub fn accept_external_android_update(
    data: &[u8],
    signature: &[u8],
    channel: &str,
    installed: &str,
    cache: &Path,
    staged: &str,
    confirmed: (&str, &str),
) -> Result<UpdateResult, String> {
    let release = verify_external_catalog(data, signature, channel, installed, cache)?
        .ok_or_else(|| "already up to date".to_string())?;
    if confirmed != (release.version.as_str(), release.sha256.as_str()) {
        return Err("the available release changed; check for updates again".into());
    }
    if !safe_name(staged) || !staged.starts_with("android-") || !staged.ends_with(".part") {
        return Err("invalid staged installer".into());
    }
    let source = cache.join(staged);
    let metadata = fs::symlink_metadata(&source).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() != release.bytes ||
        digest_file(&source).as_deref() != Some(release.sha256.as_str()) {
        return Err("installer size or SHA-256 mismatch".into());
    }
    let dir = cache.join(channel);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let target = dir.join(&release.name);
    fs::rename(&source, &target).map_err(|e| e.to_string())?;
    save_channel_watermark(&dir, &release)?;
    cleanup_old_cached_installers(&dir, &release.name);
    Ok(UpdateResult {
        path: target.to_string_lossy().into_owned(),
        downloaded: release.bytes,
        reused: 0,
    })
}

#[cfg(test)]
fn check_catalog_bytes(
    data: &[u8],
    channel: &str,
    installed: [u32; 3],
) -> Result<Option<Release>, String> {
    check_catalog_bytes_with_watermark(data, channel, installed, None)
}

fn check_catalog_bytes_with_watermark(
    data: &[u8],
    channel: &str,
    installed: [u32; 3],
    watermark: Option<&ChannelWatermark>,
) -> Result<Option<Release>, String> {
    let raw: serde_json::Value =
        serde_json::from_slice(data).map_err(|e| format!("invalid channels.json: {e}"))?;
    let obj = raw
        .as_object()
        .ok_or_else(|| "invalid channels.json: root is not an object".to_string())?;
    let entry = obj
        .get(channel)
        .cloned()
        .ok_or_else(|| "unsupported update channel".to_string())?;
    let r: Release =
        serde_json::from_value(entry).map_err(|e| format!("invalid channel entry: {e}"))?;
    let Some(candidate) = parse_version(&r.version) else {
        return Err("invalid release version".into());
    };
    if !safe_name(&r.tag)
        || !channel_tag_allowed(channel, &r.tag, &r.version)
        || !safe_name(&r.name)
        || !channel_extension_allowed(channel, &r.name)
        || !valid_hash(&r.sha256)
        || !valid_hash(&r.map_sha256)
        || r.bytes < 1
        || r.bytes > MAX_SIZE
        || (!r.cdn_url.is_empty() && r.cdn_url != format!("{CDN}{}", release_path(RELEASE, &r)))
        || (!r.min_compatible_protocol_version.is_empty()
            && parse_version(&r.min_compatible_protocol_version).is_none())
    {
        return Err("invalid release metadata".into());
    }
    if let Some(wm) = watermark {
        let Some(wm_ver) = parse_version(&wm.version) else {
            return Err("invalid persisted update watermark".into());
        };
        if (r.epoch, candidate) < (wm.epoch, wm_ver) {
            return Err(format!(
                "update rollback rejected for {channel}: candidate ({}, {}) < watermark ({}, {})",
                r.epoch, r.version, wm.epoch, wm.version
            ));
        }
    }
    Ok((candidate > installed).then_some(r))
}

fn watermark_path(channel_dir: &Path) -> PathBuf {
    channel_dir.join(".watermark.json")
}

fn load_channel_watermark(channel_dir: &Path) -> Result<Option<ChannelWatermark>, String> {
    let bytes = match fs::read(watermark_path(channel_dir)) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("failed to read persisted update watermark: {e}")),
    };
    let wm: ChannelWatermark = serde_json::from_slice(&bytes)
        .map_err(|e| format!("corrupted persisted update watermark: {e}"))?;
    if parse_version(&wm.version).is_none() {
        return Err("corrupted persisted update watermark: invalid version".into());
    }
    Ok(Some(wm))
}

/// Reject a previously superseded candidate before the desktop client starts
/// downloading. The caller must have verified the catalog signature.
pub fn validate_windows_suite_candidate(channel_dir: &Path, release: &Release) -> Result<(), String> {
    if !channel_tag_allowed("win-suite", &release.tag, &release.version)
        || (!release.min_compatible_protocol_version.is_empty()
            && parse_version(&release.min_compatible_protocol_version).is_none())
    {
        return Err("invalid Windows suite tag or compatibility version".into());
    }
    let candidate = parse_version(&release.version).ok_or("invalid Windows suite version")?;
    if let Some(wm) = load_channel_watermark(channel_dir)? {
        let previous = parse_version(&wm.version).ok_or("invalid Windows suite watermark")?;
        if (release.epoch, candidate) < (wm.epoch, previous) {
            return Err("Windows suite update rollback rejected".into());
        }
    }
    Ok(())
}

/// Persist only after the entire Windows installer has passed SHA-256 verification.
pub fn record_verified_windows_suite(channel_dir: &Path, release: &Release) -> Result<(), String> {
    validate_windows_suite_candidate(channel_dir, release)?;
    save_channel_watermark(channel_dir, release)
}

fn save_channel_watermark(channel_dir: &Path, release: &Release) -> Result<(), String> {
    let Some(candidate) = parse_version(&release.version) else {
        return Err("invalid release version".into());
    };
    if let Some(existing) = load_channel_watermark(channel_dir)? {
        if let Some(existing_ver) = parse_version(&existing.version) {
            if (release.epoch, candidate) < (existing.epoch, existing_ver) {
                return Err("update rollback rejected against persisted watermark".into());
            }
            if (release.epoch, candidate) == (existing.epoch, existing_ver) {
                return Ok(());
            }
        }
    }
    let wm = ChannelWatermark {
        epoch: release.epoch,
        version: release.version.clone(),
    };
    let bytes = serde_json::to_vec(&wm).map_err(|e| e.to_string())?;
    let path = watermark_path(channel_dir);
    let tmp = channel_dir.join(format!(".watermark-{}.tmp", uuid::Uuid::new_v4().simple()));
    fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

static LAST_CACHE_ROOT: Mutex<Option<PathBuf>> = Mutex::new(None);

fn remember_cache_root(cache_root: &Path) {
    if let Ok(mut slot) = LAST_CACHE_ROOT.lock() {
        *slot = Some(cache_root.to_path_buf());
    }
}

fn default_watermark_dir(channel: &str) -> Option<PathBuf> {
    if let Some(env_dir) = std::env::var_os("PIULINK_UPDATE_CACHE_DIR") {
        let p = PathBuf::from(env_dir);
        if p.is_absolute() {
            return Some(p.join(channel));
        }
    }
    if let Ok(slot) = LAST_CACHE_ROOT.lock() {
        if let Some(root) = slot.as_ref() {
            return Some(root.join(channel));
        }
    }
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let p = PathBuf::from(local).join("PiuLink").join("updates").join(channel);
            if p.is_absolute() {
                return Some(p);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            let p = PathBuf::from(home)
                .join("Library")
                .join("Caches")
                .join("PiuLink")
                .join("updates")
                .join(channel);
            if p.is_absolute() {
                return Some(p);
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
            let p = PathBuf::from(xdg).join("piulink").join("updates").join(channel);
            if p.is_absolute() {
                return Some(p);
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            let p = PathBuf::from(home)
                .join(".cache")
                .join("piulink")
                .join("updates")
                .join(channel);
            if p.is_absolute() {
                return Some(p);
            }
        }
    }
    None
}

fn try_metadata_origins<T>(mut fetch: impl FnMut(&str) -> Result<T, String>) -> Result<T, String> {
    // Never fetch update metadata (`channels.json` / `.sig` / block maps) through
    // third-party proxies such as `gh-proxy.org`. Only official and GitHub raw origins
    // are allowed for metadata; third-party CDN is restricted to hash-verified binaries.
    let origins = [OFFICIAL, RAW];
    let mut errors = Vec::with_capacity(origins.len());
    for origin in origins {
        match fetch(origin) {
            Ok(value) => return Ok(value),
            Err(err) => errors.push(err),
        }
    }
    Err(errors.join("; "))
}

pub fn check(channel: &str, installed: &str) -> Result<Option<Release>, String> {
    let Some(installed_ver) = parse_version(installed) else {
        return Err("invalid installed version".into());
    };
    if !safe_name(channel) {
        return Err("invalid update channel".into());
    }
    let watermark = match default_watermark_dir(channel) {
        Some(d) => load_channel_watermark(&d)?,
        None => None,
    };
    try_metadata_origins(|origin| check_catalog(origin, channel, installed_ver, watermark.as_ref()))
}

pub fn check_with_cache(channel: &str, installed: &str, cache: &str) -> Result<Option<Release>, String> {
    let Some(installed_ver) = parse_version(installed) else {
        return Err("invalid installed version".into());
    };
    let cache_path = Path::new(cache);
    if !safe_name(channel) || !cache_path.is_absolute() {
        return Err("invalid update directory".into());
    }
    remember_cache_root(cache_path);
    let watermark = load_channel_watermark(&cache_path.join(channel))?;
    try_metadata_origins(|origin| check_catalog(origin, channel, installed_ver, watermark.as_ref()))
}

pub const ANNOUNCEMENTS_URL: &str = "https://atipiu.github.io/PiuLink-Community/announcements.json";
pub const ANNOUNCEMENTS_FALLBACK_URL: &str = "https://blog.atipiu.org/piulink/announcements.json";
pub const ANNOUNCEMENTS_BYTE_LIMIT: usize = 16_384;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnnouncementItem {
    pub id: String,
    pub title: String,
    pub body: String,
}

pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate.trim_start_matches(['v', 'V'])), parse_version(current.trim_start_matches(['v', 'V']))) {
        (Some(c), Some(cur)) => c > cur,
        _ => false,
    }
}

pub fn announcement_item_id(title: &str, body: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(title.as_bytes());
    hasher.update(b"\n");
    hasher.update(body.as_bytes());
    hex_lower(&hasher.finalize()[..12])
}

fn valid_announcement_text(id: Option<&str>, title: &str, body: &str) -> Option<AnnouncementItem> {
    let title = title.trim();
    let body = body.trim();
    if title.is_empty() || body.is_empty() {
        return None;
    }
    if title.chars().count() > 100 || body.chars().count() > 600 {
        return None;
    }
    let resolved_id = id
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 64)
        .map(str::to_string)
        .unwrap_or_else(|| announcement_item_id(title, body));
    Some(AnnouncementItem {
        id: resolved_id,
        title: title.to_string(),
        body: body.to_string(),
    })
}

fn contains_han(text: &str) -> bool {
    text.chars().any(|c| {
        let code = c as u32;
        (0x3400..=0x4DBF).contains(&code)
            || (0x4E00..=0x9FFF).contains(&code)
            || (0xF900..=0xFAFF).contains(&code)
    })
}

pub fn parse_announcements_json(raw: &str, lang: &str) -> Result<Vec<AnnouncementItem>, String> {
    if raw.len() > ANNOUNCEMENTS_BYTE_LIMIT {
        return Err("announcements payload exceeded 16 KiB limit".into());
    }
    let root: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid announcements json: {e}"))?;
    if root.get("version").and_then(|v| v.as_u64()) != Some(1) {
        return Err("unsupported announcements schema version".into());
    }
    let Some(entries) = root.get("items").and_then(|v| v.as_array()) else {
        return Err("announcements missing items array".into());
    };
    let lang_lower = lang.trim().to_ascii_lowercase().replace('_', "-");
    let is_zh = lang_lower.is_empty() || lang_lower.starts_with("zh");
    let is_zh_tw = lang_lower.contains("hant")
        || lang_lower.starts_with("zh-tw")
        || lang_lower.starts_with("zh-hk")
        || lang_lower.starts_with("zh-mo");

    let mut out = Vec::new();
    for entry in entries.iter().take(3) {
        let locales = entry.get("locales").and_then(|v| v.as_object());
        let chosen = if let Some(map) = locales {
            let mut found = None;
            if is_zh_tw {
                found = map
                    .iter()
                    .find(|(k, _)| {
                        let kl = k.to_ascii_lowercase().replace('_', "-");
                        kl == "zh-tw" || kl == "zh-hk" || kl == "zh-hant"
                    })
                    .map(|(_, v)| v);
            } else if !is_zh {
                found = map
                    .iter()
                    .find(|(k, _)| {
                        let kl = k.to_ascii_lowercase().replace('_', "-");
                        kl == lang_lower || kl == lang_lower.split('-').next().unwrap_or("")
                    })
                    .or_else(|| map.iter().find(|(k, _)| k.eq_ignore_ascii_case("en")))
                    .map(|(_, v)| v);
            }
            found
        } else {
            None
        };

        let explicit_id = entry.get("id").and_then(|v| v.as_str());
        if let Some(loc) = chosen {
            if let (Some(t), Some(b)) = (
                loc.get("title").and_then(|v| v.as_str()),
                loc.get("body").and_then(|v| v.as_str()),
            ) {
                if let Some(item) = valid_announcement_text(explicit_id, t, b) {
                    out.push(item);
                    continue;
                }
            }
        }

        if let (Some(t), Some(b)) = (
            entry.get("title").and_then(|v| v.as_str()),
            entry.get("body").and_then(|v| v.as_str()),
        ) {
            if !is_zh && (contains_han(t) || contains_han(b)) {
                continue;
            }
            if let Some(item) = valid_announcement_text(explicit_id, t, b) {
                out.push(item);
            }
        }
    }
    Ok(out)
}

pub fn fetch_announcements(lang: &str) -> Result<Vec<AnnouncementItem>, String> {
    let mut errors = Vec::new();
    for url in [ANNOUNCEMENTS_URL, ANNOUNCEMENTS_FALLBACK_URL] {
        match read_url(url, ANNOUNCEMENTS_BYTE_LIMIT) {
            Ok(bytes) => {
                let text = match std::str::from_utf8(&bytes) {
                    Ok(t) => t,
                    Err(_) => {
                        errors.push(format!("{url}: invalid utf-8"));
                        continue;
                    }
                };
                match parse_announcements_json(text, lang) {
                    Ok(items) => return Ok(items),
                    Err(err) => errors.push(format!("{url}: {err}")),
                }
            }
            Err(err) => errors.push(format!("{url}: {err}")),
        }
    }
    Err(errors.join("; "))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Section {
    start: u64,
    end: u64,
}

fn missing_spans(blocks: &[Block], local: &HashMap<Block, u64>) -> Vec<Section> {
    let mut spans: Vec<Section> = Vec::new();
    let mut pos = 0u64;
    for b in blocks {
        let end = pos + b.size as u64;
        if !local.contains_key(b) {
            if let Some(last) = spans.last_mut().filter(|s| pos - s.end <= (64 << 10)) {
                last.end = end;
            } else {
                spans.push(Section { start: pos, end });
            }
        }
        pos = end;
    }
    while spans.len() > 32 {
        let mut best = 0usize;
        for i in 1..spans.len() - 1 {
            if spans[i + 1].start - spans[i].end < spans[best + 1].start - spans[best].end {
                best = i;
            }
        }
        spans[best].end = spans[best + 1].end;
        spans.remove(best + 1);
    }
    spans
}

fn digest_file(path: &Path) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let mut h = Sha256::new();
    io::copy(&mut f, &mut h).ok()?;
    Some(hex_lower(&h.finalize()))
}

fn load_map(r: &Release) -> Result<Vec<Block>, String> {
    try_metadata_origins(|origin| read_map(origin, r))
}

fn read_map(origin: &str, r: &Release) -> Result<Vec<Block>, String> {
    let raw_map = read_url(&format!("{origin}maps/{}.gz", r.map_sha256), 2 << 20)?;
    if hex_lower(&Sha256::digest(&raw_map)) != r.map_sha256 {
        return Err("block map digest mismatch".into());
    }
    let gz = GzDecoder::new(raw_map.as_slice());
    let blocks: Vec<Block> = serde_json::from_reader(gz.take(4 << 20))
        .map_err(|e| format!("invalid block map JSON: {e}"))?;
    let mut total = 0u64;
    for b in &blocks {
        if !(1..=MAX_BLOCK).contains(&b.size) || !valid_hash(&b.hash) {
            return Err("invalid block entry".into());
        }
        total += b.size as u64;
    }
    if total != r.bytes {
        return Err("invalid block map size".into());
    }
    Ok(blocks)
}

pub fn prepare(channel: &str, installed: &str, cache: &str, seed: &str) -> Result<UpdateResult, String> {
    prepare_inner(channel, installed, cache, seed, None)
}

pub fn prepare_confirmed(
    channel: &str,
    installed: &str,
    cache: &str,
    seed: &str,
    version: &str,
    sha256: &str,
) -> Result<UpdateResult, String> {
    if parse_version(version).is_none() || !valid_hash(sha256) {
        return Err("invalid confirmed release".into());
    }
    prepare_inner(channel, installed, cache, seed, Some((version, sha256)))
}

fn cleanup_old_cached_installers(dir: &Path, keep_name: &str) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if safe_name(name_str)
                && name_str != keep_name
                && entry.file_type().is_ok_and(|t| t.is_file())
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn prepare_inner(
    channel: &str,
    installed: &str,
    cache: &str,
    seed: &str,
    confirmed: Option<(&str, &str)>,
) -> Result<UpdateResult, String> {
    let cache_path = Path::new(cache);
    if !safe_name(channel) || !cache_path.is_absolute() {
        return Err("invalid update directory".into());
    }
    let dir = cache_path.join(channel);
    let r = check_with_cache(channel, installed, cache)?
        .ok_or_else(|| "already up to date".to_string())?;
    if let Some((ver, sha)) = confirmed {
        if r.version != ver || r.sha256 != sha {
            return Err("the available release changed; check for updates again".into());
        }
    }
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let target = dir.join(&r.name);
    if digest_file(&target).as_deref() == Some(r.sha256.as_str()) {
        // Full package SHA-256 is verified; persist watermark and prune stale cached installers.
        save_channel_watermark(&dir, &r)?;
        cleanup_old_cached_installers(&dir, &r.name);
        return Ok(UpdateResult {
            path: target.to_string_lossy().into_owned(),
            downloaded: 0,
            reused: r.bytes,
        });
    }
    let blocks = load_map(&r)?;
    let chosen_seed = if !seed.is_empty() {
        Some(PathBuf::from(seed))
    } else {
        fs::read_dir(&dir)
            .ok()
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| safe_name(n) && n != r.name)
            })
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .max_by_key(|(m, _)| *m)
            .map(|(_, p)| p)
    };
    let mut local = HashMap::new();
    let mut base_file = chosen_seed.and_then(|path| {
        let file = File::open(path).ok()?;
        let metadata = file.metadata().ok()?;
        if !metadata.is_file() || metadata.len() > MAX_SIZE {
            return None;
        }
        let scanned = scan_blocks(&file, |pos, block| {
            local.insert(block, pos);
            Ok(())
        });
        if scanned.is_err() {
            local.clear();
            return None;
        }
        Some(file)
    });
    let primary_url = if r.cdn_url.is_empty() {
        format!("{CDN}{}", release_path(RELEASE, &r))
    } else {
        r.cdn_url.clone()
    };
    match prepare_from(
        &r,
        &dir,
        &target,
        &blocks,
        &mut local,
        base_file.as_mut(),
        &primary_url,
    ) {
        Ok(res) => Ok(res),
        Err((true, e1)) => {
            let backup_url = release_path(RELEASE, &r);
            prepare_from(
                &r,
                &dir,
                &target,
                &blocks,
                &mut local,
                base_file.as_mut(),
                &backup_url,
            )
            .map_err(|(_, e2)| format!("{e1}; {e2}"))
        }
        Err((false, e1)) => Err(e1),
    }
}

fn prepare_from(
    r: &Release,
    dir: &Path,
    target: &Path,
    blocks: &[Block],
    local: &mut HashMap<Block, u64>,
    mut base_file: Option<&mut File>,
    address: &str,
) -> Result<UpdateResult, (bool, String)> {
    let tmp_path = dir.join(format!(".part-{}.tmp", uuid::Uuid::new_v4().simple()));
    let result = (|| -> Result<UpdateResult, (bool, String)> {
        let mut tmp = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&tmp_path)
            .map_err(|e| (false, e.to_string()))?;
        let mut pos = 0u64;
        if let Some(base) = base_file.as_deref_mut() {
            let mut copy_buf = vec![0u8; 64 << 10];
            for b in blocks {
                if let Some(&off) = local.get(b) {
                    tmp.seek(SeekFrom::Start(pos)).map_err(|e| (false, e.to_string()))?;
                    if base.seek(SeekFrom::Start(off)).is_err() {
                        local.clear();
                        break;
                    }
                    let mut rem = b.size;
                    while rem > 0 {
                        let step = rem.min(copy_buf.len());
                        if base.read_exact(&mut copy_buf[..step]).is_err() {
                            local.clear();
                            break;
                        }
                        tmp.write_all(&copy_buf[..step])
                            .map_err(|e| (false, e.to_string()))?;
                        rem -= step;
                    }
                }
                pos += b.size as u64;
            }
        }
        let mut network = 0u64;
        let mut reused = r.bytes;
        let agent = Arc::new(http_agent(Duration::from_secs(600)));
        for span in missing_spans(blocks, local) {
            let full = fetch_range(&agent, address, &mut tmp, span, r.bytes)
                .map_err(|e| (true, e))?;
            if full {
                network = r.bytes;
                reused = 0;
                break;
            }
            let len = span.end - span.start;
            network += len;
            reused = reused.saturating_sub(len);
        }
        tmp.flush().map_err(|e| (false, e.to_string()))?;
        drop(tmp);
        if digest_file(&tmp_path).as_deref() != Some(r.sha256.as_str()) {
            return Err((true, "installer SHA-256 mismatch".into()));
        }
        #[cfg(target_os = "macos")]
        apply_macos_quarantine(&tmp_path);
        if let Err(e) = fs::rename(&tmp_path, target) {
            if digest_file(target).as_deref() != Some(r.sha256.as_str()) {
                return Err((false, e.to_string()));
            }
        }
        // Persist rollback watermark only AFTER full package SHA-256 verification succeeds.
        save_channel_watermark(dir, r).map_err(|e| (false, e))?;
        // Keep only the newly verified installer in the channel cache to prevent unbounded disk growth.
        cleanup_old_cached_installers(dir, &r.name);
        Ok(UpdateResult {
            path: target.to_string_lossy().into_owned(),
            downloaded: network,
            reused,
        })
    })();
    let _ = fs::remove_file(&tmp_path);
    result
}

fn fetch_range(
    agent: &Agent,
    address: &str,
    out: &mut File,
    span: Section,
    total: u64,
) -> Result<bool, String> {
    let range_hdr = format!("bytes={}-{}", span.start, span.end - 1);
    let mut resp = get_with_allowed_redirects(agent, address, Some(&range_hdr))?;
    let status = resp.status().as_u16();
    let full = status == 200;
    let target = if full {
        Section { start: 0, end: total }
    } else if status == 206 {
        let expected = format!("bytes {}-{}/{}", span.start, span.end - 1, total);
        let actual = resp
            .headers()
            .get("Content-Range")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if actual != expected {
            return Err("mismatched Content-Range header".into());
        }
        span
    } else {
        return Err(format!("invalid update range response ({status})"));
    };
    if resp.headers().get("content-encoding").is_some_and(|value| {
        !value
            .to_str()
            .is_ok_and(|s| s.trim().eq_ignore_ascii_case("identity"))
    }) {
        return Err("update response was not returned as raw bytes".into());
    }
    out.seek(SeekFrom::Start(target.start))
        .map_err(|e| e.to_string())?;
    let expected_len = target.end - target.start;
    let copied = io::copy(
        &mut resp.body_mut().as_reader().take(expected_len + 1),
        out,
    )
    .map_err(|e| e.to_string())?;
    if copied != expected_len {
        return Err("truncated or oversized release response".into());
    }
    Ok(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gear_chunking_is_deterministic_and_coalesces_missing_spans() {
        let mut payload = vec![0u8; 512 << 10];
        for (i, b) in payload.iter_mut().enumerate() {
            *b = ((i ^ (i >> 8) ^ (i >> 17)).wrapping_mul(131)) as u8;
        }
        let blocks = map_reader(payload.as_slice()).unwrap();
        assert!(blocks.len() >= 2);
        let total: usize = blocks.iter().map(|b| b.size).sum();
        assert_eq!(total, payload.len());
        let mut local = HashMap::new();
        local.insert(blocks[0].clone(), 0);
        let spans = missing_spans(&blocks, &local);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].start, blocks[0].size as u64);
        assert_eq!(spans[0].end, payload.len() as u64);
    }

    #[test]
    fn metadata_origins_fall_back_official_then_raw_without_third_party_proxy() {
        let mut tried = Vec::new();
        let err = try_metadata_origins::<()>(|origin| {
            tried.push(origin.to_string());
            Err(format!("fail:{origin}"))
        })
        .unwrap_err();
        assert_eq!(tried, vec![OFFICIAL.to_string(), RAW.to_string()]);
        assert!(err.contains(OFFICIAL) && err.contains(RAW));
        assert!(!err.contains(CDN));

        let mut tried_ok = Vec::new();
        let hit = try_metadata_origins(|origin| {
            tried_ok.push(origin.to_string());
            if origin == OFFICIAL {
                Ok("from-official")
            } else {
                Err("unexpected".into())
            }
        })
        .unwrap();
        assert_eq!(hit, "from-official");
        assert_eq!(tried_ok, vec![OFFICIAL.to_string()]);

        // Bare IP origin must not be allowed.
        let ip_uri: ureq::http::Uri = "https://47.93.41.226:8443/updates/channels.json"
            .parse()
            .unwrap();
        assert!(!allowed_update_uri(&ip_uri, UpdateOrigin::Official));
    }

    #[test]
    fn ed25519_catalog_signature_roundtrip_and_tamper_rejection() {
        let (pkcs8, pub_key) = generate_signing_keypair().unwrap();
        let payload = br#"{"win-suite":{"version":"0.2.304"}}"#;
        let sig_hex = sign_catalog_bytes(payload, &pkcs8).unwrap();
        assert_eq!(sig_hex.len(), 128);
        verify_catalog_signature_with_key(payload, sig_hex.as_bytes(), &pub_key).unwrap();

        let tampered = br#"{"win-suite":{"version":"0.2.305"}}"#;
        assert!(verify_catalog_signature_with_key(tampered, sig_hex.as_bytes(), &pub_key).is_err());
        assert!(verify_catalog_signature_with_key(payload, b"not-a-sig", &pub_key).is_err());
    }

    #[test]
    fn real_channels_json_all_entries_pass_validation() {
        let raw = include_str!("../../../../updates/channels.json");
        let catalog: HashMap<String, Release> =
            serde_json::from_str(raw).expect("parse updates/channels.json");
        assert!(
            catalog.len() >= 18,
            "expected at least 18 channels, got {}",
            catalog.len()
        );
        for (channel, expected) in &catalog {
            let found = check_catalog_bytes(raw.as_bytes(), channel, [0, 0, 0])
                .unwrap_or_else(|err| panic!("channel {channel} failed validation: {err}"))
                .unwrap_or_else(|| panic!("channel {channel} did not report an update"));
            assert_eq!(&found, expected, "channel {channel} mismatch");
        }
    }

    #[test]
    fn real_channels_json_signature_is_valid() {
        let catalog = include_bytes!("../../../../updates/channels.json");
        let sig = include_bytes!("../../../../updates/channels.json.sig");
        verify_catalog_signature(catalog, sig)
            .expect("updates/channels.json.sig must match built-in Ed25519 public key");
    }

    #[test]
    fn tag_and_extension_validation_handles_platforms_v_tags_and_rejects_invalid() {
        assert!(channel_tag_allowed("win-suite", "windows-0.2.303", "0.2.303"));
        assert!(channel_tag_allowed("win-suite", "v0.2.303", "0.2.303"));
        assert!(!channel_tag_allowed("win-suite", "android-0.2.303", "0.2.303"));

        assert!(channel_tag_allowed("mac-arm64", "macos-0.1.33", "0.1.33"));
        assert!(channel_tag_allowed("mac-arm64", "v0.1.33", "0.1.33"));
        assert!(channel_extension_allowed("mac-arm64", "PiuLink-Mac-0.1.33-osx-arm64.zip"));
        assert!(channel_extension_allowed("mac-arm64", "PiuLink-Mac-0.1.33-osx-arm64.dmg"));
        assert!(!channel_extension_allowed("mac-arm64", "PiuLink-Mac-0.1.33.exe"));

        assert!(channel_tag_allowed("linux-suite", "linux-client-0.1.8", "0.1.8"));
        assert!(!channel_tag_allowed("linux-suite", "linux-client-0.1.19", "0.1.8"));
        assert!(!channel_tag_allowed("linux-suite", "linux-client-notaversion", "0.1.8"));
        assert!(channel_tag_allowed("harmony-client", "harmony-0.1.22", "0.1.22"));
        assert!(channel_extension_allowed("harmony-client", "PiuLink-HarmonyOS-0.1.22-unsigned.hap"));
    }

    #[test]
    fn announcements_parser_handles_locales_and_limits() {
        let sample = r#"{
            "version": 1,
            "items": [
                {
                    "title": "PiuLink 0.7.1 发布",
                    "body": "中文内容",
                    "locales": {
                        "en": { "title": "PiuLink 0.7.1 Released", "body": "English body" },
                        "zh-TW": { "title": "PiuLink 0.7.1 發布", "body": "繁體內容" }
                    }
                }
            ]
        }"#;
        let zh = parse_announcements_json(sample, "zh-CN").unwrap();
        assert_eq!(zh.len(), 1);
        assert_eq!(zh[0].title, "PiuLink 0.7.1 发布");

        let en = parse_announcements_json(sample, "en-US").unwrap();
        assert_eq!(en.len(), 1);
        assert_eq!(en[0].title, "PiuLink 0.7.1 Released");

        let tw = parse_announcements_json(sample, "zh-TW").unwrap();
        assert_eq!(tw.len(), 1);
        assert_eq!(tw[0].title, "PiuLink 0.7.1 發布");

        let sample_with_id = r#"{
            "version": 1,
            "items": [
                {
                    "id": "rel-v0.7.1",
                    "title": "PiuLink 0.7.1 发布",
                    "body": "中文内容",
                    "locales": {
                        "en": { "title": "PiuLink 0.7.1 Released", "body": "English body" }
                    }
                }
            ]
        }"#;
        let zh_id = parse_announcements_json(sample_with_id, "zh-CN").unwrap();
        let en_id = parse_announcements_json(sample_with_id, "en-US").unwrap();
        assert_eq!(zh_id[0].id, "rel-v0.7.1");
        assert_eq!(en_id[0].id, "rel-v0.7.1");

        assert!(is_newer_version("0.7.1", "0.7.0"));
        assert!(is_newer_version("v0.8.0", "0.7.1"));
        assert!(!is_newer_version("0.7.1", "0.7.1"));
        assert!(!is_newer_version("0.6.9", "0.7.0"));
    }

    #[test]
    fn anti_rollback_watermark_is_scoped_per_channel_and_enforces_epoch_version() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-updates-wm-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let ch_a = dir.join("win-suite");
        let ch_b = dir.join("mac-arm64");
        fs::create_dir_all(&ch_a).unwrap();
        fs::create_dir_all(&ch_b).unwrap();

        let rel_new = Release {
            version: "0.7.3".into(),
            tag: "v0.7.3".into(),
            name: "PiuLink-v0.7.3-win-x64.exe".into(),
            bytes: 1024,
            sha256: "a".repeat(64),
            map_sha256: "b".repeat(64),
            cdn_url: String::new(),
            epoch: 2,
            min_compatible_protocol_version: "0.7.0".into(),
        };
        save_channel_watermark(&ch_a, &rel_new).unwrap();
        let wm_a = load_channel_watermark(&ch_a).unwrap().unwrap();

        let catalog = serde_json::json!({
            "win-suite": {
                "version": "0.7.2",
                "tag": "v0.7.2",
                "name": "PiuLink-v0.7.2-win-x64.exe",
                "bytes": 1024,
                "sha256": "a".repeat(64),
                "mapSha256": "b".repeat(64),
                "epoch": 2
            },
            "mac-arm64": {
                "version": "0.7.1",
                "tag": "v0.7.1",
                "name": "PiuLink-v0.7.1-macos-arm64-unsigned.zip",
                "bytes": 1024,
                "sha256": "a".repeat(64),
                "mapSha256": "b".repeat(64)
            }
        });
        let raw = serde_json::to_vec(&catalog).unwrap();

        // Older version on win-suite must be rejected against ch_a watermark.
        assert!(
            check_catalog_bytes_with_watermark(&raw, "win-suite", [0, 7, 0], Some(&wm_a))
                .is_err()
        );
        // Same-epoch / lower-version on an independent channel (ch_b, no watermark) succeeds.
        let wm_b = load_channel_watermark(&ch_b).unwrap();
        assert!(wm_b.is_none());
        assert!(
            check_catalog_bytes_with_watermark(&raw, "mac-arm64", [0, 7, 0], wm_b.as_ref())
                .unwrap()
                .is_some()
        );

        // Corrupted persisted .watermark.json must fail closed rather than silently returning None.
        fs::write(watermark_path(&ch_b), b"{corrupt").unwrap();
        assert!(load_channel_watermark(&ch_b).is_err());
        assert!(save_channel_watermark(&ch_b, &rel_new).is_err());
        fs::write(
            watermark_path(&ch_b),
            br#"{"epoch":1,"version":"not-a-semver"}"#,
        )
        .unwrap();
        assert!(load_channel_watermark(&ch_b).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_old_cached_installers_keeps_target_and_watermark() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-updates-clean-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let keep = dir.join("PiuLink-v0.7.5-win-x64.exe");
        let stale = dir.join("PiuLink-v0.7.4-win-x64.exe");
        let wm = watermark_path(&dir);
        fs::write(&keep, b"new").unwrap();
        fs::write(&stale, b"old").unwrap();
        fs::write(&wm, b"{}").unwrap();

        cleanup_old_cached_installers(&dir, "PiuLink-v0.7.5-win-x64.exe");

        assert!(keep.exists());
        assert!(!stale.exists());
        assert!(wm.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
