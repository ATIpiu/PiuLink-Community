use super::FILE_TRANSFER_TRANSPORT_PROTOCOL;
use crate::config::{atomic_write, default_file_inbox, FILE_TRANSFER_PORT};
use crate::shared_text::{is_reparse_point, local_data_dir};
use anyhow::{bail, Result};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf, Prefix};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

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
            directory_v1: true,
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
    #[serde(default)]
    pub shared_dirs: Vec<String>,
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
            shared_dirs: Vec::new(),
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
        if let Ok(existing_meta) = fs::symlink_metadata(&dest) {
            if is_reparse_point(&existing_meta) || !existing_meta.is_file() {
                bail!(
                    "Staging destination is not a regular file: {}",
                    dest.display()
                );
            }
            bail!("Staging file already exists: {file_name_str}");
        }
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

pub(super) fn open_regular_source_file(source: &Path) -> Result<File> {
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

pub(super) fn validate_local_inbox_path(path: &Path) -> Result<()> {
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

pub(super) fn validate_no_reparse_components(path: &Path) -> Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "piulink-ft-manager-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn stage_file_rejects_duplicate_missing_and_invalid_sources() {
        let dir = temp_dir("stage-negatives");
        let mgr = FileTransferManager::new(dir.join("file-transfer.json"), dir.join("staging"));

        // Missing source file.
        let missing = dir.join("does-not-exist.txt");
        let err_missing = mgr.stage_file(&missing).unwrap_err();
        assert!(
            err_missing.to_string().contains("does not exist"),
            "unexpected missing error: {err_missing}"
        );

        // Empty path.
        let err_empty = mgr.stage_file(Path::new("")).unwrap_err();
        assert!(
            err_empty.to_string().contains("does not exist"),
            "unexpected empty-path error: {err_empty}"
        );

        // Directory (not a regular file).
        let err_dir = mgr.stage_file(&dir).unwrap_err();
        assert!(
            err_dir.to_string().contains("regular file"),
            "unexpected directory error: {err_dir}"
        );

        // Duplicate staging file error.
        let source = dir.join("sample.txt");
        fs::write(&source, b"hello world").unwrap();
        let staged = mgr.stage_file(&source).unwrap();
        assert_eq!(staged.name, "sample.txt");
        assert_eq!(staged.size_bytes, 11);

        let err_dup = mgr.stage_file(&source).unwrap_err();
        assert!(
            err_dup.to_string().contains("already exists"),
            "unexpected duplicate error: {err_dup}"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
