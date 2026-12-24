//! Pure-Rust file transfer session tracker & queue manager for PiuLink Linux Client.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    Send,
    Receive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferState {
    Queued,
    InProgress,
    Completed,
    Paused,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferItem {
    pub id: String,
    pub host_uuid: String,
    pub direction: TransferDirection,
    pub local_path: String,
    pub remote_name: String,
    pub size_bytes: u64,
    pub transferred_bytes: u64,
    pub sha256: Option<String>,
    pub state: TransferState,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileTransferStore {
    pub items: Vec<TransferItem>,
}

impl FileTransferStore {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("read file transfer queue {}", path.display()))?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let raw = serde_json::to_string_pretty(self)?;
        piulink_client_app::write_file_atomic(path, raw.as_bytes())?;
        Ok(())
    }

    pub fn enqueue_send(&mut self, host_uuid: &str, local_path: &Path) -> Result<TransferItem> {
        let meta = fs::symlink_metadata(local_path)
            .with_context(|| format!("stat file {}", local_path.display()))?;
        if meta.file_type().is_symlink() {
            bail!("refusing to send symlink: {}", local_path.display());
        }
        if !meta.is_file() {
            bail!("not a regular file: {}", local_path.display());
        }
        let remote_name = local_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let sha256 = Some(
            compute_file_sha256(local_path)
                .with_context(|| format!("read/hash local file {}", local_path.display()))?,
        );
        let item = TransferItem {
            id: Uuid::new_v4().to_string(),
            host_uuid: host_uuid.to_string(),
            direction: TransferDirection::Send,
            local_path: local_path.to_string_lossy().to_string(),
            remote_name,
            size_bytes: meta.len(),
            transferred_bytes: 0,
            sha256,
            state: TransferState::Queued,
            error: None,
        };
        self.items.push(item.clone());
        Ok(item)
    }

    pub fn mark_in_progress(&mut self, id: &str) {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.state = TransferState::InProgress;
            item.error = None;
        }
    }

    pub fn mark_completed(&mut self, id: &str, transferred_bytes: u64) {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.state = TransferState::Completed;
            item.transferred_bytes = transferred_bytes;
            item.error = None;
        }
    }

    pub fn mark_failed(&mut self, id: &str, err: impl Into<String>) {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.state = TransferState::Failed;
            item.error = Some(err.into());
        }
    }

    pub fn record_receive(
        &mut self,
        host_uuid: &str,
        remote_name: &str,
        local_path: &Path,
        size_bytes: u64,
    ) -> Result<TransferItem> {
        let sha256 = Some(
            compute_file_sha256(local_path)
                .with_context(|| format!("read/hash local file {}", local_path.display()))?,
        );
        let item = TransferItem {
            id: Uuid::new_v4().to_string(),
            host_uuid: host_uuid.to_string(),
            direction: TransferDirection::Receive,
            local_path: local_path.to_string_lossy().to_string(),
            remote_name: remote_name.to_string(),
            size_bytes,
            transferred_bytes: size_bytes,
            sha256,
            state: TransferState::Completed,
            error: None,
        };
        self.items.push(item.clone());
        Ok(item)
    }

    pub fn cancel(&mut self, id: &str) -> bool {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.state = TransferState::Cancelled;
            return true;
        }
        false
    }

    pub fn clear_finished(&mut self) -> usize {
        let before = self.items.len();
        self.items.retain(|i| {
            !matches!(
                i.state,
                TransferState::Completed | TransferState::Cancelled | TransferState::Failed
            )
        });
        before.saturating_sub(self.items.len())
    }
}

pub fn compute_file_sha256(path: &Path) -> Result<String> {
    let mut f = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02X}");
    }
    Ok(out)
}

pub fn default_download_dir() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    home.join("Downloads").join("PiuLink")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enqueue_send_rejects_missing_or_directory_and_hashes_regular_file() {
        let dir = std::env::temp_dir().join(format!("piulink-files-test-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sample.txt");
        fs::write(&file, b"hello").unwrap();

        let mut store = FileTransferStore::default();
        let item = store.enqueue_send("host-1", &file).unwrap();
        assert!(item.sha256.is_some());
        assert_eq!(item.size_bytes, 5);

        let missing = dir.join("missing.txt");
        assert!(store.enqueue_send("host-1", &missing).is_err());
        assert!(store.enqueue_send("host-1", &dir).is_err());

        let store_path = dir.join("files.json");
        store.save(&store_path).unwrap();
        let reloaded = FileTransferStore::load(&store_path).unwrap();
        assert_eq!(reloaded.items.len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
