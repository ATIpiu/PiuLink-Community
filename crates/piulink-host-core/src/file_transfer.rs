//! Pure-Rust file transfer receive directory configuration, token rotation,
//! and staged file listing.

use crate::access_authority::DeviceAccessAuthority;
use crate::config::{atomic_write, default_file_inbox, FILE_TRANSFER_PORT};
use crate::shared_text::{is_reparse_point, local_data_dir};
use crate::tls_identity::{compute_cert_sha256_upper, HostTlsIdentity};
use anyhow::{bail, Result};
use rand::RngCore;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use subtle::ConstantTimeEq;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use uuid::Uuid;

pub const FILE_TRANSFER_TRANSPORT_PROTOCOL: &str = "tls-v2";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferPairResponse {
    pub status: String,
    pub transport: String,
    pub port: u16,
    pub tls: bool,
    pub protocol: String,
    pub token: String,
    pub host_fingerprint: String,
    pub directory_v1: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiver_port: Option<u16>,
    pub paired: bool,
}

impl FileTransferPairResponse {
    pub fn ready(
        cfg: &FileTransferConfig,
        host_fingerprint: impl Into<String>,
        receiver_port: Option<u16>,
    ) -> Self {
        Self {
            status: "ready".to_string(),
            transport: FILE_TRANSFER_TRANSPORT_PROTOCOL.to_string(),
            port: cfg.listen_port,
            tls: true,
            protocol: FILE_TRANSFER_TRANSPORT_PROTOCOL.to_string(),
            token: cfg.token.clone(),
            host_fingerprint: host_fingerprint.into(),
            directory_v1: false,
            receiver_port,
            paired: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferPeer {
    pub device_id: String,
    pub device_name: String,
    pub address: String,
    pub port: u16,
    pub certificate_fingerprint: String,
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferConfig {
    pub inbox_dir: String,
    pub listen_port: u16,
    pub token: String,
    pub token_rotated_at: String,
    pub max_file_size_mb: u64,
    #[serde(default)]
    pub peers: Vec<FileTransferPeer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagedFileEntry {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub modified_at: String,
}

#[derive(Debug, Clone)]
pub struct FileTransferManager {
    config_path: PathBuf,
    staging_dir: PathBuf,
}

impl Default for FileTransferManager {
    fn default() -> Self {
        let root = local_data_dir().join("PiuLink").join("RustHost");
        Self {
            config_path: root.join("file-transfer.json"),
            staging_dir: root.join("staging"),
        }
    }
}

impl FileTransferManager {
    pub fn new(config_path: PathBuf, staging_dir: PathBuf) -> Self {
        Self {
            config_path,
            staging_dir,
        }
    }

    pub fn config_path(&self) -> &Path {
        &self.config_path
    }

    pub fn staging_dir(&self) -> &Path {
        &self.staging_dir
    }

    pub fn load_or_create(&self) -> Result<FileTransferConfig> {
        if self.config_path.is_file() {
            if let Ok(bytes) = fs::read(&self.config_path) {
                if let Ok(cfg) = serde_json::from_slice::<FileTransferConfig>(&bytes) {
                    if !cfg.token.is_empty() && !cfg.inbox_dir.trim().is_empty() {
                        return Ok(cfg);
                    }
                }
            }
        }
        let cfg = FileTransferConfig {
            inbox_dir: default_file_inbox(),
            listen_port: FILE_TRANSFER_PORT,
            token: generate_token(),
            token_rotated_at: now_rfc3339(),
            max_file_size_mb: 4096,
            peers: Vec::new(),
        };
        self.save(&cfg)?;
        Ok(cfg)
    }

    pub fn save(&self, cfg: &FileTransferConfig) -> Result<()> {
        if let Some(parent) = self.config_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(cfg)?;
        atomic_write(&self.config_path, &bytes)
    }

    /// Updates the receive directory and creates it if it does not exist.
    pub fn set_inbox_dir(&self, dir: &Path) -> Result<FileTransferConfig> {
        let trimmed = dir.to_string_lossy().trim().to_string();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            bail!("Receive directory cannot be empty or contain control characters.");
        }
        let path = Path::new(&trimmed);
        validate_local_inbox_path(path)?;
        fs::create_dir_all(path)?;
        validate_no_reparse_components(path)?;
        let mut cfg = self.load_or_create()?;
        cfg.inbox_dir = trimmed;
        self.save(&cfg)?;
        Ok(cfg)
    }

    /// Rotates the transfer bearer token and persists the new configuration.
    pub fn rotate_token(&self) -> Result<FileTransferConfig> {
        let mut cfg = self.load_or_create()?;
        cfg.token = generate_token();
        cfg.token_rotated_at = now_rfc3339();
        self.save(&cfg)?;
        Ok(cfg)
    }

    pub fn upsert_peer(&self, peer: FileTransferPeer) -> Result<FileTransferConfig> {
        let mut cfg = self.load_or_create()?;
        cfg.peers.retain(|p| {
            !p.certificate_fingerprint
                .eq_ignore_ascii_case(&peer.certificate_fingerprint)
                && p.device_id != peer.device_id
        });
        cfg.peers.push(peer);
        self.save(&cfg)?;
        Ok(cfg)
    }

    /// Registers or updates a paired peer. When `receiver_port` is `None` (send-only pair),
    /// any previously registered non-zero `port` for that peer is preserved instead of
    /// overwritten; new send-only peers are stored with `port = 0` so outbound delivery skips them.
    pub fn register_paired_peer(
        &self,
        device_id: String,
        device_name: String,
        address: String,
        receiver_port: Option<u16>,
        certificate_fingerprint: String,
        token: String,
    ) -> Result<(FileTransferConfig, Option<u16>)> {
        let mut cfg = self.load_or_create()?;
        let existing_port = cfg
            .peers
            .iter()
            .find(|p| {
                p.certificate_fingerprint
                    .eq_ignore_ascii_case(&certificate_fingerprint)
                    || p.device_id == device_id
            })
            .map(|p| p.port)
            .filter(|&p| p != 0);
        let effective_port = receiver_port.or(existing_port);
        cfg.peers.retain(|p| {
            !p.certificate_fingerprint
                .eq_ignore_ascii_case(&certificate_fingerprint)
                && p.device_id != device_id
        });
        cfg.peers.push(FileTransferPeer {
            device_id,
            device_name,
            address,
            port: effective_port.unwrap_or(0),
            certificate_fingerprint,
            token,
        });
        self.save(&cfg)?;
        Ok((cfg, effective_port))
    }

    pub fn list_peers(&self) -> Result<Vec<FileTransferPeer>> {
        Ok(self.load_or_create()?.peers)
    }

    /// Lists all files currently staged in `staging_dir`, sorted by name.
    pub fn list_staged_files(&self) -> Result<Vec<StagedFileEntry>> {
        if !self.staging_dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut entries = Vec::new();
        for item in fs::read_dir(&self.staging_dir)? {
            let Ok(entry) = item else { continue };
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let modified_at = meta
                .modified()
                .ok()
                .map(|st| OffsetDateTime::from(st))
                .and_then(|dt| dt.format(&Rfc3339).ok())
                .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string());
            entries.push(StagedFileEntry {
                name: entry.file_name().to_string_lossy().to_string(),
                path: path.to_string_lossy().to_string(),
                size_bytes: meta.len(),
                modified_at,
            });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(entries)
    }

    /// Copies a file into `staging_dir` for outbound transfer and returns its staged entry.
    pub fn stage_file(&self, source: &Path) -> Result<StagedFileEntry> {
        let src_meta = fs::symlink_metadata(source)
            .map_err(|_| anyhow::anyhow!("Source file does not exist: {}", source.display()))?;
        if is_reparse_point(&src_meta) || !src_meta.is_file() {
            bail!("Source must be a regular file (not a symlink or directory): {}", source.display());
        }
        let cfg = self.load_or_create()?;
        let max_bytes = cfg.max_file_size_mb.saturating_mul(1024 * 1024);
        if src_meta.len() > max_bytes {
            bail!(
                "Source file exceeds maximum allowed size ({} MB).",
                cfg.max_file_size_mb
            );
        }
        let Some(file_name) = source.file_name() else {
            bail!("Source path has no file name.");
        };
        let file_name_str = file_name.to_string_lossy();
        if file_name_str.is_empty()
            || file_name_str == "."
            || file_name_str == ".."
            || file_name_str.contains(['/', '\\', '\0'])
            || file_name_str.chars().any(char::is_control)
        {
            bail!("Invalid source file name.");
        }
        fs::create_dir_all(&self.staging_dir)?;
        if let Ok(stage_meta) = fs::symlink_metadata(&self.staging_dir) {
            if is_reparse_point(&stage_meta) || !stage_meta.is_dir() {
                bail!("Staging directory is invalid or a reparse point.");
            }
        }
        let dest = self.staging_dir.join(file_name);
        let mut src_file = open_regular_source_file(source)?;
        let mut dst_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)?;

        let copy_res = (|| -> Result<u64> {
            let mut buf = [0u8; 64 * 1024];
            let mut total = 0u64;
            loop {
                let n = src_file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                total = total.saturating_add(n as u64);
                if total > max_bytes {
                    bail!(
                        "Source file exceeded maximum allowed size ({} MB) during copy.",
                        cfg.max_file_size_mb
                    );
                }
                dst_file.write_all(&buf[..n])?;
            }
            dst_file.sync_all()?;
            Ok(total)
        })();

        match copy_res {
            Ok(size_bytes) => Ok(StagedFileEntry {
                name: file_name_str.to_string(),
                path: dest.to_string_lossy().to_string(),
                size_bytes,
                modified_at: now_rfc3339(),
            }),
            Err(err) => {
                drop(dst_file);
                let _ = fs::remove_file(&dest);
                Err(err)
            }
        }
    }
}

fn open_regular_source_file(source: &Path) -> Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Avoid blocking forever if a Unix FIFO was swapped in at `source` after symlink_metadata.
        #[cfg(target_os = "macos")]
        const FLAGS: i32 = 0x0004 | 0x0100; // O_NONBLOCK | O_NOFOLLOW
        #[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
        const FLAGS: i32 = 0x0800 | 0o100000; // O_NONBLOCK | O_NOFOLLOW
        #[cfg(all(
            target_os = "linux",
            not(any(target_arch = "aarch64", target_arch = "arm"))
        ))]
        const FLAGS: i32 = 0x0800 | 0o400000; // O_NONBLOCK | O_NOFOLLOW
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        const FLAGS: i32 = 0x0004 | 0x0100;
        opts.custom_flags(FLAGS);
    }
    let file = opts.open(source)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        bail!(
            "Source must be a regular file (not a FIFO, symlink, or directory): {}",
            source.display()
        );
    }
    Ok(file)
}

fn validate_local_inbox_path(path: &Path) -> Result<()> {
    let mut has_root = false;
    let mut has_disk_prefix = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => match p.kind() {
                Prefix::Disk(_) | Prefix::VerbatimDisk(_) => has_disk_prefix = true,
                _ => bail!("Receive directory must be a local drive path (not UNC or device path)."),
            },
            Component::RootDir => has_root = true,
            Component::ParentDir => bail!("Receive directory must not contain '..' segments."),
            Component::CurDir | Component::Normal(_) => {}
        }
    }
    if cfg!(windows) {
        if !has_disk_prefix || !has_root {
            bail!("Receive directory must be an absolute local drive path.");
        }
    } else if !has_root {
        bail!("Receive directory must be an absolute path.");
    }
    validate_no_reparse_components(path)
}

fn validate_no_reparse_components(path: &Path) -> Result<()> {
    let mut acc = PathBuf::new();
    for comp in path.components() {
        acc.push(comp.as_os_str());
        if matches!(comp, Component::Prefix(_) | Component::RootDir) {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(&acc) {
            if is_reparse_point(&meta) {
                bail!("Receive directory path contains a symlink or reparse point.");
            }
        }
    }
    Ok(())
}

fn generate_token() -> String {
    let mut bytes = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "2026-01-01T00:00:00Z".to_string())
}

const TRANSFER_MAGIC_FILE: &[u8; 8] = b"PIULINK1";
const TRANSFER_MAGIC_DIR: &[u8; 8] = b"PIULINKD";

/// Pure-Rust mTLS File Transfer server (port 48012), matching C# `FileTransferServer.cs`.
pub struct FileTransferTlsServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FileTransferTlsServer {
    pub fn start(
        bind_addr: SocketAddr,
        manager: FileTransferManager,
        authority: Arc<Mutex<DeviceAccessAuthority>>,
        identity: &HostTlsIdentity,
    ) -> Result<Self> {
        let tls_config = identity.build_server_config()?;
        let listener = TcpListener::bind(bind_addr)?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();

        let thread = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let mgr = manager.clone();
                        let auth = authority.clone();
                        let cfg = tls_config.clone();
                        let _ = thread::Builder::new()
                            .name("ft-tls-conn".to_string())
                            .spawn(move || {
                                let _ = handle_tls_transfer(stream, &mgr, &auth, cfg);
                            });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(e) if is_transient_accept_error(&e) => {
                        thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            addr,
            stop,
            thread: Some(thread),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn is_transient_accept_error(err: &std::io::Error) -> bool {
    if matches!(
        err.kind(),
        std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::TimedOut
            | std::io::ErrorKind::InvalidInput
    ) {
        return true;
    }
    #[cfg(unix)]
    if let Some(code) = err.raw_os_error() {
        if matches!(code, 12 | 22 | 23 | 24 | 55 | 71 | 100 | 105) {
            return true;
        }
    }
    #[cfg(windows)]
    if let Some(code) = err.raw_os_error() {
        if matches!(
            code,
            10004 | 10022 | 10024 | 10035 | 10053 | 10054 | 10055 | 10060
        ) {
            return true;
        }
    }
    false
}

impl Drop for FileTransferTlsServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn sanitize_transfer_filename(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("received-file")
        .trim();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control()
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "received-file".to_string()
    } else {
        cleaned
    }
}

fn commit_unique_file(temp_path: &Path, inbox_dir: &Path, file_name: &str) -> Result<PathBuf> {
    let candidate = inbox_dir.join(file_name);
    if !candidate.exists() {
        fs::rename(temp_path, &candidate)?;
        return Ok(candidate);
    }
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    for idx in 1..=9999u32 {
        let name = if ext.is_empty() {
            format!("{stem} ({idx})")
        } else {
            format!("{stem} ({idx}).{ext}")
        };
        let next = inbox_dir.join(name);
        if !next.exists() {
            fs::rename(temp_path, &next)?;
            return Ok(next);
        }
    }
    bail!("Exhausted unique filename attempts in inbox.");
}

fn handle_tls_transfer(
    stream: TcpStream,
    manager: &FileTransferManager,
    authority: &Arc<Mutex<DeviceAccessAuthority>>,
    tls_config: Arc<ServerConfig>,
) -> Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;

    let conn = ServerConnection::new(tls_config)?;
    let mut tls = StreamOwned::new(conn, stream);
    while tls.conn.is_handshaking() {
        tls.conn.complete_io(&mut tls.sock)?;
    }
    let Some(peer_cert) = tls.conn.peer_certificates().and_then(|c| c.first()) else {
        let _ = tls.write_all(&[0u8]);
        return Ok(());
    };
    let peer_fp = compute_cert_sha256_upper(peer_cert);
    let is_paired = {
        let mut guard = authority.lock().unwrap_or_else(|e| e.into_inner());
        guard.reload_from_disk();
        guard
            .devices()
            .iter()
            .any(|d| d.trusted && d.fingerprint.eq_ignore_ascii_case(&peer_fp))
    };
    if !is_paired {
        let _ = tls.write_all(&[0u8]);
        return Ok(());
    }

    let mut header = [0u8; 22];
    tls.read_exact(&mut header)?;
    let is_dir = &header[0..8] == TRANSFER_MAGIC_DIR;
    if !is_dir && &header[0..8] != TRANSFER_MAGIC_FILE {
        let _ = tls.write_all(&[0u8]);
        bail!("Invalid transfer protocol magic.");
    }
    let device_len = u16::from_be_bytes([header[8], header[9]]) as usize;
    let token_len = u16::from_be_bytes([header[10], header[11]]) as usize;
    let name_len = u16::from_be_bytes([header[12], header[13]]) as usize;
    let size = i64::from_be_bytes(header[14..22].try_into()?);

    let cfg = manager.load_or_create()?;
    let max_bytes = cfg.max_file_size_mb.saturating_mul(1024 * 1024);
    if !(8..=128).contains(&device_len)
        || !(32..=128).contains(&token_len)
        || !(1..=512).contains(&name_len)
        || size < 0
        || (size as u64) > max_bytes
    {
        let _ = tls.write_all(&[0u8]);
        bail!("Invalid transfer header bounds.");
    }

    let mut fields = vec![0u8; device_len + token_len + name_len];
    tls.read_exact(&mut fields)?;
    let _device_id = std::str::from_utf8(&fields[0..device_len])?;
    let token = &fields[device_len..device_len + token_len];
    let raw_name = std::str::from_utf8(&fields[device_len + token_len..])?;

    if token.ct_eq(cfg.token.as_bytes()).unwrap_u8() != 1 {
        let _ = tls.write_all(&[0u8]);
        bail!("Unauthorized file transfer token.");
    }

    let inbox = PathBuf::from(&cfg.inbox_dir);
    validate_local_inbox_path(&inbox)?;
    fs::create_dir_all(&inbox)?;

    let temp_path = inbox.join(format!(".piulink-{}.tmp", Uuid::new_v4().simple()));
    let write_res: Result<()> = (|| {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        let mut remaining = size as u64;
        let mut buf = [0u8; 65536];
        tls.sock.set_read_timeout(Some(Duration::from_secs(120)))?;
        while remaining > 0 {
            let to_read = (remaining as usize).min(buf.len());
            let n = tls.read(&mut buf[..to_read])?;
            if n == 0 {
                bail!("Transfer interrupted before EOF.");
            }
            out.write_all(&buf[..n])?;
            remaining -= n as u64;
        }
        out.flush()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&temp_path);
        let _ = tls.write_all(&[0u8]);
        return Err(err);
    }

    let safe_name = sanitize_transfer_filename(raw_name);
    if is_dir {
        if let Err(err) = unpack_directory_stream(&temp_path, &inbox, &safe_name) {
            let _ = fs::remove_file(&temp_path);
            let _ = tls.write_all(&[0u8]);
            return Err(err);
        }
        let _ = fs::remove_file(&temp_path);
    } else if let Err(err) = commit_unique_file(&temp_path, &inbox, &safe_name) {
        let _ = fs::remove_file(&temp_path);
        let _ = tls.write_all(&[0u8]);
        return Err(err);
    }

    tls.write_all(&[1u8])?;
    tls.flush()?;
    Ok(())
}

fn validate_safe_rel_subpath(raw: &str) -> Result<PathBuf> {
    if raw.is_empty() || raw.len() > 512 || raw.chars().any(char::is_control) {
        bail!("Invalid relative path in directory transfer.");
    }
    let p = Path::new(raw);
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg.to_str().unwrap_or("");
                if s.is_empty() || s == "." || s == ".." {
                    bail!("Invalid path segment in directory transfer.");
                }
                clean.push(seg);
            }
            _ => bail!("Disallowed path component in directory transfer."),
        }
    }
    if clean.as_os_str().is_empty() {
        bail!("Empty relative path in directory transfer.");
    }
    Ok(clean)
}

fn unpack_directory_stream(temp_path: &Path, inbox_dir: &Path, dir_name: &str) -> Result<PathBuf> {
    let mut f = File::open(temp_path)?;
    let mut count_buf = [0u8; 4];
    f.read_exact(&mut count_buf)?;
    let count = u32::from_be_bytes(count_buf);
    if count > 10_000 {
        bail!("Directory transfer exceeds maximum file count.");
    }

    let mut target_root = inbox_dir.join(dir_name);
    if target_root.exists() {
        for idx in 1..=9999u32 {
            let candidate = inbox_dir.join(format!("{dir_name} ({idx})"));
            if !candidate.exists() {
                target_root = candidate;
                break;
            }
        }
    }
    fs::create_dir_all(&target_root)?;

    for _ in 0..count {
        let mut len_buf = [0u8; 2];
        f.read_exact(&mut len_buf)?;
        let path_len = u16::from_be_bytes(len_buf) as usize;
        if path_len == 0 || path_len > 512 {
            bail!("Invalid entry path length in directory transfer.");
        }
        let mut path_bytes = vec![0u8; path_len];
        f.read_exact(&mut path_bytes)?;
        let rel_str = std::str::from_utf8(&path_bytes)?;
        let rel = validate_safe_rel_subpath(rel_str)?;

        let mut size_buf = [0u8; 8];
        f.read_exact(&mut size_buf)?;
        let mut remaining = u64::from_be_bytes(size_buf);

        let dest = target_root.join(&rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
            validate_no_reparse_components(parent)?;
        }
        let mut out = OpenOptions::new().write(true).create_new(true).open(&dest)?;
        let mut buf = [0u8; 65536];
        while remaining > 0 {
            let chunk = (remaining as usize).min(buf.len());
            f.read_exact(&mut buf[..chunk])?;
            out.write_all(&buf[..chunk])?;
            remaining -= chunk as u64;
        }
        out.flush()?;
    }
    Ok(target_root)
}

#[derive(Debug)]
struct PinnedHostCertVerifier {
    expected_fp_upper: String,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for PinnedHostCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls_pki_types::CertificateDer<'_>,
        _intermediates: &[rustls_pki_types::CertificateDer<'_>],
        _server_name: &rustls_pki_types::ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls_pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let actual = compute_cert_sha256_upper(end_entity);
        if actual
            .as_bytes()
            .ct_eq(self.expected_fp_upper.as_bytes())
            .unwrap_u8()
            == 1
        {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadSignature,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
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
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Pure-Rust mTLS File Transfer client (`FileTransferSender.cs` replacement).
pub struct FileTransferTlsClient;

impl FileTransferTlsClient {
    fn connect_tls(
        addr: SocketAddr,
        expected_server_fp: &str,
        client_identity: &HostTlsIdentity,
    ) -> Result<rustls::StreamOwned<rustls::ClientConnection, TcpStream>> {
        let mut cert_reader = std::io::Cursor::new(client_identity.cert_pem.as_bytes());
        let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut key_reader = std::io::Cursor::new(client_identity.key_pem.as_bytes());
        let key = rustls_pemfile::private_key(&mut key_reader)?
            .ok_or_else(|| anyhow::anyhow!("Missing client private key"))?;

        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = Arc::new(PinnedHostCertVerifier {
            expected_fp_upper: expected_server_fp.trim().to_ascii_uppercase(),
            provider: provider.clone(),
        });
        let client_cfg = Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()?
                .dangerous()
                .with_custom_certificate_verifier(verifier)
                .with_client_auth_cert(certs, key)?,
        );
        let server_name = rustls_pki_types::ServerName::try_from("localhost")?;
        let conn = rustls::ClientConnection::new(client_cfg, server_name)?;
        let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
        tcp.set_read_timeout(Some(Duration::from_secs(120)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(120)))?;
        Ok(rustls::StreamOwned::new(conn, tcp))
    }

    pub fn send_bytes(
        addr: SocketAddr,
        expected_server_fp: &str,
        client_identity: &HostTlsIdentity,
        device_id: &str,
        token: &str,
        file_name: &str,
        payload: &[u8],
    ) -> Result<()> {
        let mut tls = Self::connect_tls(addr, expected_server_fp, client_identity)?;
        let size = payload.len() as i64;
        tls.write_all(TRANSFER_MAGIC_FILE)?;
        tls.write_all(&(device_id.len() as u16).to_be_bytes())?;
        tls.write_all(&(token.len() as u16).to_be_bytes())?;
        tls.write_all(&(file_name.len() as u16).to_be_bytes())?;
        tls.write_all(&size.to_be_bytes())?;
        tls.write_all(device_id.as_bytes())?;
        tls.write_all(token.as_bytes())?;
        tls.write_all(file_name.as_bytes())?;
        tls.write_all(payload)?;
        tls.flush()?;

        let mut ack = [0u8; 1];
        tls.read_exact(&mut ack)?;
        if ack[0] != 1 {
            bail!("Remote receiver rejected file transfer.");
        }
        Ok(())
    }

    pub fn send_file(
        addr: SocketAddr,
        expected_server_fp: &str,
        client_identity: &HostTlsIdentity,
        device_id: &str,
        token: &str,
        source_path: &Path,
    ) -> Result<()> {
        let mut src = open_regular_source_file(source_path)?;
        let size = src.metadata()?.len() as i64;
        let name = source_path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| anyhow::anyhow!("Invalid file name"))?;

        let mut tls = Self::connect_tls(addr, expected_server_fp, client_identity)?;

        tls.write_all(TRANSFER_MAGIC_FILE)?;
        tls.write_all(&(device_id.len() as u16).to_be_bytes())?;
        tls.write_all(&(token.len() as u16).to_be_bytes())?;
        tls.write_all(&(name.len() as u16).to_be_bytes())?;
        tls.write_all(&size.to_be_bytes())?;
        tls.write_all(device_id.as_bytes())?;
        tls.write_all(token.as_bytes())?;
        tls.write_all(name.as_bytes())?;

        let mut buf = [0u8; 65536];
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            tls.write_all(&buf[..n])?;
        }
        tls.flush()?;

        let mut ack = [0u8; 1];
        tls.read_exact(&mut ack)?;
        if ack[0] != 1 {
            bail!("Remote receiver rejected file transfer.");
        }
        Ok(())
    }
}

/// Attempts to deliver a file to all paired peers recorded in `FileTransferManager`.
/// Returns `(sent_count, errors)`.
pub fn send_file_to_paired_peers(
    ft: &FileTransferManager,
    root_dir: &Path,
    source_path: &Path,
) -> (usize, Vec<String>) {
    let Ok(peers) = ft.list_peers() else {
        return (0, Vec::new());
    };
    if peers.is_empty() {
        return (0, Vec::new());
    }
    let Ok(identity) = HostTlsIdentity::load_or_create(root_dir) else {
        return (0, vec!["Host TLS identity unavailable.".to_string()]);
    };
    let mut sent = 0usize;
    let mut errors = Vec::new();
    for peer in peers {
        if peer.port == 0 || peer.address.trim().is_empty() {
            continue;
        }
        let Ok(ip) = peer.address.parse::<std::net::IpAddr>() else {
            continue;
        };
        let addr = SocketAddr::new(ip, peer.port);
        match FileTransferTlsClient::send_file(
            addr,
            &peer.certificate_fingerprint,
            &identity,
            &peer.device_id,
            &peer.token,
            source_path,
        ) {
            Ok(()) => sent += 1,
            Err(err) => errors.push(format!("{} ({addr}): {err}", peer.device_name)),
        }
    }
    (sent, errors)
}

/// Attempts to deliver a UTF-8 text payload as a `.txt` file to all paired peers.
/// Returns `(sent_count, errors)`.
pub fn send_text_to_paired_peers(
    ft: &FileTransferManager,
    root_dir: &Path,
    file_name: &str,
    text: &str,
) -> (usize, Vec<String>) {
    let Ok(peers) = ft.list_peers() else {
        return (0, Vec::new());
    };
    if peers.is_empty() {
        return (0, Vec::new());
    }
    let Ok(identity) = HostTlsIdentity::load_or_create(root_dir) else {
        return (0, vec!["Host TLS identity unavailable.".to_string()]);
    };
    let mut sent = 0usize;
    let mut errors = Vec::new();
    for peer in peers {
        if peer.port == 0 || peer.address.trim().is_empty() {
            continue;
        }
        let Ok(ip) = peer.address.parse::<std::net::IpAddr>() else {
            continue;
        };
        let addr = SocketAddr::new(ip, peer.port);
        match FileTransferTlsClient::send_bytes(
            addr,
            &peer.certificate_fingerprint,
            &identity,
            &peer.device_id,
            &peer.token,
            file_name,
            text.as_bytes(),
        ) {
            Ok(()) => sent += 1,
            Err(err) => errors.push(format!("{} ({addr}): {err}", peer.device_name)),
        }
    }
    (sent, errors)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "piulink-ft-{tag}-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn file_transfer_config_token_rotation_and_staging() {
        let dir = temp_dir("mgr");
        let mgr = FileTransferManager::new(dir.join("ft.json"), dir.join("staging"));

        let cfg1 = mgr.load_or_create().unwrap();
        assert_eq!(cfg1.token.len(), 48);
        assert_eq!(cfg1.listen_port, FILE_TRANSFER_PORT);

        let new_inbox = dir.join("my-inbox");
        let cfg2 = mgr.set_inbox_dir(&new_inbox).unwrap();
        assert!(new_inbox.is_dir());
        assert_eq!(cfg2.inbox_dir, new_inbox.to_string_lossy());

        let cfg3 = mgr.rotate_token().unwrap();
        assert_ne!(cfg3.token, cfg2.token);
        assert_eq!(cfg3.inbox_dir, cfg2.inbox_dir);

        // Stage a file and list it
        let src = dir.join("hello.txt");
        fs::write(&src, b"piulink-transfer-payload").unwrap();
        let staged = mgr.stage_file(&src).unwrap();
        assert_eq!(staged.name, "hello.txt");
        assert_eq!(staged.size_bytes, 24);

        let list = mgr.list_staged_files().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "hello.txt");

        // Re-staging the same filename must fail cleanly due to create_new
        assert!(mgr.stage_file(&src).is_err());

        // Reject relative, parent-traversal, and UNC inbox paths
        assert!(mgr.set_inbox_dir(Path::new("relative\\inbox")).is_err());
        assert!(mgr.set_inbox_dir(&dir.join("..").join("escape")).is_err());
        #[cfg(windows)]
        assert!(mgr.set_inbox_dir(Path::new(r"\\server\share\inbox")).is_err());

        // Enforce max_file_size_mb
        let mut small_cfg = mgr.load_or_create().unwrap();
        small_cfg.max_file_size_mb = 0;
        mgr.save(&small_cfg).unwrap();
        let src2 = dir.join("too-big.txt");
        fs::write(&src2, b"1").unwrap();
        assert!(mgr.stage_file(&src2).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn register_paired_peer_preserves_existing_receiver_port_and_reports_directory_v1_false() {
        let dir = temp_dir("pair-port");
        let mgr = FileTransferManager::new(dir.join("ft.json"), dir.join("staging"));
        let cfg0 = mgr.load_or_create().unwrap();

        let resp = FileTransferPairResponse::ready(&cfg0, "HOSTFP", Some(48013));
        assert!(!resp.directory_v1);
        assert_eq!(resp.receiver_port, Some(48013));

        // First pair registers receiver port 48013.
        let (_, port1) = mgr
            .register_paired_peer(
                "dev-12345678".into(),
                "Desktop".into(),
                "192.168.1.50".into(),
                Some(48013),
                "FP-AAA".into(),
                cfg0.token.clone(),
            )
            .unwrap();
        assert_eq!(port1, Some(48013));

        // Subsequent send-only pair (receiver_port = None) must NOT overwrite 48013.
        let (cfg2, port2) = mgr
            .register_paired_peer(
                "dev-12345678".into(),
                "Desktop Renamed".into(),
                "192.168.1.51".into(),
                None,
                "fp-aaa".into(),
                cfg0.token.clone(),
            )
            .unwrap();
        assert_eq!(port2, Some(48013));
        assert_eq!(cfg2.peers.len(), 1);
        assert_eq!(cfg2.peers[0].port, 48013);
        assert_eq!(cfg2.peers[0].device_name, "Desktop Renamed");
        assert_eq!(cfg2.peers[0].address, "192.168.1.51");

        // New send-only peer without prior port stores port = 0 and returns None.
        let (cfg3, port3) = mgr
            .register_paired_peer(
                "dev-87654321".into(),
                "Phone".into(),
                "192.168.1.60".into(),
                None,
                "FP-BBB".into(),
                cfg0.token.clone(),
            )
            .unwrap();
        assert_eq!(port3, None);
        assert_eq!(cfg3.peers.len(), 2);
        let phone = cfg3.peers.iter().find(|p| p.device_id == "dev-87654321").unwrap();
        assert_eq!(phone.port, 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[derive(Debug)]
    struct AcceptAnyServerCert;

    impl rustls::client::danger::ServerCertVerifier for AcceptAnyServerCert {
        fn verify_server_cert(
            &self,
            _end_entity: &rustls_pki_types::CertificateDer<'_>,
            _intermediates: &[rustls_pki_types::CertificateDer<'_>],
            _server_name: &rustls_pki_types::ServerName<'_>,
            _ocsp: &[u8],
            _now: rustls_pki_types::UnixTime,
        ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        }

        fn verify_tls12_signature(
            &self,
            _message: &[u8],
            _cert: &rustls_pki_types::CertificateDer<'_>,
            _dss: &rustls::DigitallySignedStruct,
        ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error>
        {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }

        fn verify_tls13_signature(
            &self,
            _message: &[u8],
            _cert: &rustls_pki_types::CertificateDer<'_>,
            _dss: &rustls::DigitallySignedStruct,
        ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error>
        {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }

        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            #[allow(deprecated)]
            rustls::crypto::ring::default_provider()
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    #[test]
    fn file_transfer_tls_server_receives_and_verifies_token() {
        let dir = temp_dir("tls-rx");
        let inbox = dir.join("inbox");
        let mgr = FileTransferManager::new(dir.join("ft.json"), dir.join("staging"));
        let cfg = mgr.set_inbox_dir(&inbox).unwrap();

        let host_id = HostTlsIdentity::load_or_create(&dir).unwrap();
        let client_id = HostTlsIdentity::generate().unwrap();
        let mut auth = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
        auth.register_device(&client_id.fingerprint_sha256_upper, "Tablet", true)
            .unwrap();
        let shared_auth = Arc::new(Mutex::new(auth));

        let mut server = FileTransferTlsServer::start(
            "127.0.0.1:0".parse().unwrap(),
            mgr,
            shared_auth,
            &host_id,
        )
        .unwrap();
        let addr = server.local_addr();

        let mut cert_reader = std::io::Cursor::new(client_id.cert_pem.as_bytes());
        let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        let mut key_reader = std::io::Cursor::new(client_id.key_pem.as_bytes());
        let key = rustls_pemfile::private_key(&mut key_reader).unwrap().unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let client_cfg = Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert))
                .with_client_auth_cert(certs, key)
                .unwrap(),
        );

        let dev_id = "device-12345678";
        let name = "demo.txt";
        let payload = b"hello-rust-file-transfer";
        let server_name = rustls_pki_types::ServerName::try_from("localhost").unwrap();
        let conn = rustls::ClientConnection::new(client_cfg, server_name).unwrap();
        let tcp = TcpStream::connect(addr).unwrap();
        let mut tls = rustls::StreamOwned::new(conn, tcp);

        tls.write_all(TRANSFER_MAGIC_FILE).unwrap();
        tls.write_all(&(dev_id.len() as u16).to_be_bytes()).unwrap();
        tls.write_all(&(cfg.token.len() as u16).to_be_bytes()).unwrap();
        tls.write_all(&(name.len() as u16).to_be_bytes()).unwrap();
        tls.write_all(&(payload.len() as i64).to_be_bytes()).unwrap();
        tls.write_all(dev_id.as_bytes()).unwrap();
        tls.write_all(cfg.token.as_bytes()).unwrap();
        tls.write_all(name.as_bytes()).unwrap();
        tls.write_all(payload).unwrap();
        tls.flush().unwrap();

        let mut ack = [0u8; 1];
        tls.read_exact(&mut ack).unwrap();
        assert_eq!(ack[0], 1);
        assert_eq!(fs::read(inbox.join("demo.txt")).unwrap(), payload);

        server.stop();
        let _ = fs::remove_dir_all(&dir);
    }
}
