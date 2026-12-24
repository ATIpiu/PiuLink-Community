//! 5-step power-loss-safe atomic persistence store for `settings.json` / `host-settings.json`.
//!
//! Commit protocol:
//! 1. Acquire in-process `Mutex` + cross-process exclusive file lock (`settings.json.lock`).
//! 2. Check `revision` (CAS) against on-disk document, validate, increment `revision += 1`, stamp `updatedAt`.
//! 3. Create unique temp file (`<name>.tmp.<pid>.<uuid>`) in the same directory (`0o600` on Unix),
//!    `write_all` full UTF-8 JSON, and `sync_all`.
//! 4. Rolling `.bak` backup: only when the current on-disk primary parses as a valid v2 document,
//!    copy it durably to `<name>.bak` (`sync_all`), preventing corrupt/empty files from poisoning `.bak`.
//! 5. Atomic replace: `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` on Windows,
//!    or `fs::rename` + parent directory `sync_all` on Unix.

use crate::error::{Result, SettingsError};
use crate::paths::{PrivilegeScope, SettingsFilePaths};
use crate::schema::{HostStreamProfile, SettingsDocument, SCHEMA_VERSION};
use chrono::Utc;
use fs2::FileExt;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use uuid::Uuid;

/// Outcome of loading a settings document from disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadStatus {
    /// Loaded cleanly from the primary settings file.
    LoadedPrimary,
    /// Primary was missing or corrupt; recovered cleanly from rolling `.bak`.
    RecoveredFromBackup,
    /// Neither primary nor backup existed; returned a fresh default document (revision 0).
    InitializedDefault,
}

/// Crash-safe, CAS-protected settings store bound to a single [`SettingsFilePaths`].
pub struct SettingsStore {
    paths: SettingsFilePaths,
    in_process_lock: Mutex<()>,
}

impl SettingsStore {
    /// Create a store bound to explicit [`SettingsFilePaths`].
    pub fn new(paths: SettingsFilePaths) -> Self {
        Self {
            paths,
            in_process_lock: Mutex::new(()),
        }
    }

    /// Create a store bound to a custom primary path and privilege scope.
    pub fn at_path(scope: PrivilegeScope, primary: PathBuf) -> Self {
        Self::new(SettingsFilePaths::from_primary(scope, primary))
    }

    /// Create a store for the OS-default user-mode client settings path.
    pub fn default_client() -> Self {
        Self::new(SettingsFilePaths::default_client())
    }

    /// Create a store for the OS-default service-mode host settings path.
    pub fn default_service_host() -> Self {
        Self::new(SettingsFilePaths::default_service_host())
    }

    pub fn paths(&self) -> &SettingsFilePaths {
        &self.paths
    }

    /// Load the current document from disk, automatically falling back to `.bak` if primary is
    /// corrupt or truncated, or returning a fresh default document if no file exists yet.
    pub fn load(&self) -> Result<SettingsDocument> {
        let (doc, _) = self.load_with_status()?;
        Ok(doc)
    }

    /// Load the current document along with its [`LoadStatus`].
    pub fn load_with_status(&self) -> Result<(SettingsDocument, LoadStatus)> {
        let _guard = self.in_process_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _flock = self.acquire_process_lock()?;
        self.load_unlocked()
    }

    /// Atomically commit `doc` if and only if the current on-disk revision equals `expected_revision`.
    /// On success, increments `doc.revision`, stamps `doc.updated_at`, and returns the new revision.
    pub fn save_cas(&self, doc: &mut SettingsDocument, expected_revision: u64) -> Result<u64> {
        let _guard = self.in_process_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _flock = self.acquire_process_lock()?;
        self.save_cas_unlocked(doc, expected_revision)
    }

    /// Load, apply `mutate`, and atomically commit with CAS protection.
    pub fn update_cas<F>(&self, expected_revision: u64, mutate: F) -> Result<SettingsDocument>
    where
        F: FnOnce(&mut SettingsDocument) -> Result<()>,
    {
        let _guard = self.in_process_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _flock = self.acquire_process_lock()?;
        let (mut doc, _) = self.load_unlocked()?;
        if doc.revision != expected_revision {
            return Err(SettingsError::RevisionConflict {
                expected: expected_revision,
                actual: doc.revision,
            });
        }
        mutate(&mut doc)?;
        self.save_cas_unlocked(&mut doc, expected_revision)?;
        Ok(doc)
    }

    /// Atomically patch ONLY `client.hosts[host_uuid].settings` (in-stream toolbar / per-host edit).
    /// Guarantees `client.defaults` and all other hosts are never modified.
    pub fn patch_host<F>(
        &self,
        host_uuid: &str,
        expected_revision: u64,
        patch_fn: F,
    ) -> Result<SettingsDocument>
    where
        F: FnOnce(&mut HostStreamProfile),
    {
        self.update_cas(expected_revision, |doc| {
            let client = doc.client.as_mut().ok_or(SettingsError::MissingClientNamespace)?;
            client.patch_host_settings(host_uuid, patch_fn)
        })
    }

    fn load_unlocked(&self) -> Result<(SettingsDocument, LoadStatus)> {
        match read_and_validate_document(&self.paths.primary) {
            Ok(doc) => Ok((doc, LoadStatus::LoadedPrimary)),
            Err(SettingsError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
                // Primary is absent: check rolling `.bak`. Only return `InitializedDefault`
                // if `.bak` is also absent (`NotFound`); any unreadable/corrupt/unsupported `.bak`
                // must surface its error rather than silently resetting to defaults.
                match read_and_validate_document(&self.paths.backup) {
                    Ok(bak_doc) => Ok((bak_doc, LoadStatus::RecoveredFromBackup)),
                    Err(SettingsError::Io { source, .. })
                        if source.kind() == ErrorKind::NotFound =>
                    {
                        let default_doc = match self.paths.scope {
                            PrivilegeScope::UserClient => SettingsDocument::new_client_only(),
                            PrivilegeScope::ServiceHost => SettingsDocument::new_host_only(),
                        };
                        Ok((default_doc, LoadStatus::InitializedDefault))
                    }
                    Err(bak_err) => Err(bak_err),
                }
            }
            // Never fall back to `.bak` on unsupported schema version or non-NotFound I/O errors.
            Err(err @ SettingsError::UnsupportedSchemaVersion { .. }) => Err(err),
            Err(err @ SettingsError::Io { .. }) => Err(err),
            // Primary content is corrupt (JSON or validation error): try rolling `.bak`.
            Err(primary_err) => match read_and_validate_document(&self.paths.backup) {
                Ok(bak_doc) => Ok((bak_doc, LoadStatus::RecoveredFromBackup)),
                Err(err @ SettingsError::UnsupportedSchemaVersion { .. }) => Err(err),
                Err(_) => Err(primary_err),
            },
        }
    }

    fn save_cas_unlocked(
        &self,
        doc: &mut SettingsDocument,
        expected_revision: u64,
    ) -> Result<u64> {
        doc.validate()?;

        // Step 2: CAS check against current on-disk state (primary, or backup if primary corrupt).
        let (current_on_disk, current_primary_valid_bytes, corrupt_primary_to_archive) =
            self.inspect_existing_for_cas()?;
        if current_on_disk != expected_revision {
            return Err(SettingsError::RevisionConflict {
                expected: expected_revision,
                actual: current_on_disk,
            });
        }

        let next_revision = expected_revision.checked_add(1).ok_or_else(|| {
            SettingsError::Validation("settings revision counter overflow".into())
        })?;
        // Mutate a staged clone so that any serialization or persistence failure leaves the
        // caller's `&mut SettingsDocument` (`revision` / `updated_at`) completely untouched.
        let mut staged = doc.clone();
        staged.revision = next_revision;
        staged.updated_at = Some(Utc::now().to_rfc3339());

        let serialized = serde_json::to_vec_pretty(&staged)?;

        // Ensure parent directory exists.
        if let Some(parent) = self.paths.primary.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|source| SettingsError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
        }

        // Step 3: Write unique temp file in same directory (`0o600` on Unix) + sync_all.
        let tmp_path = unique_temp_path(&self.paths.primary);
        if let Err(err) = write_private_synced(&tmp_path, &serialized) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        // Step 4: Rolling `.bak` backup ONLY if current primary parsed as valid v2 JSON.
        // Abort before overwriting primary if writing or replacing the rolling `.bak` fails.
        if let Some(valid_bytes) = current_primary_valid_bytes {
            let bak_tmp = unique_temp_path(&self.paths.backup);
            if let Err(err) = write_private_synced(&bak_tmp, &valid_bytes) {
                eprintln!(
                    "[piulink-settings] ERROR: failed to write backup temp file {}: {err}",
                    bak_tmp.display()
                );
                let _ = fs::remove_file(&bak_tmp);
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
            if let Err(err) = atomic_replace_file(&bak_tmp, &self.paths.backup) {
                eprintln!(
                    "[piulink-settings] ERROR: failed to replace backup {}: {err}",
                    self.paths.backup.display()
                );
                let _ = fs::remove_file(&bak_tmp);
                let _ = fs::remove_file(&tmp_path);
                return Err(err);
            }
        } else if corrupt_primary_to_archive {
            if let Err(err) = archive_corrupt_primary(&self.paths.primary) {
                eprintln!(
                    "[piulink-settings] WARN: failed to archive corrupt primary {}: {err}",
                    self.paths.primary.display()
                );
            }
        }

        // Step 5: Atomic replace (MoveFileExW WRITE_THROUGH on Windows, rename + dir sync on Unix).
        if let Err(err) = atomic_replace_file(&tmp_path, &self.paths.primary) {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }

        // Only update the caller's in-memory document after atomic persistence succeeds.
        doc.revision = staged.revision;
        doc.updated_at = staged.updated_at;

        Ok(next_revision)
    }

    fn inspect_existing_for_cas(&self) -> Result<(u64, Option<Vec<u8>>, bool)> {
        match fs::read(&self.paths.primary) {
            Ok(bytes) => match parse_and_validate_bytes(&bytes) {
                Ok(existing) => Ok((existing.revision, Some(bytes), false)),
                // Never treat an unsupported schema version as corrupt or revision 0.
                Err(err @ SettingsError::UnsupportedSchemaVersion { .. }) => Err(err),
                // Primary exists but is corrupt; check `.bak` for revision continuity,
                // and do NOT return primary bytes so `.bak` is never poisoned.
                Err(_) => match read_and_validate_document(&self.paths.backup) {
                    Ok(bak_doc) => Ok((bak_doc.revision, None, false)),
                    Err(SettingsError::Io { source, .. })
                        if source.kind() == ErrorKind::NotFound =>
                    {
                        Ok((0, None, true))
                    }
                    Err(err @ SettingsError::UnsupportedSchemaVersion { .. }) => Err(err),
                    Err(err @ SettingsError::Io { .. }) => Err(err),
                    Err(_) => Ok((0, None, true)),
                },
            },
            Err(e) if e.kind() == ErrorKind::NotFound => {
                match read_and_validate_document(&self.paths.backup) {
                    Ok(bak_doc) => Ok((bak_doc.revision, None, false)),
                    Err(SettingsError::Io { source, .. })
                        if source.kind() == ErrorKind::NotFound =>
                    {
                        Ok((0, None, false))
                    }
                    Err(err @ SettingsError::UnsupportedSchemaVersion { .. }) => Err(err),
                    Err(err @ SettingsError::Io { .. }) => Err(err),
                    Err(_) => Ok((0, None, false)),
                }
            }
            Err(source) => Err(SettingsError::Io {
                path: self.paths.primary.clone(),
                source,
            }),
        }
    }

    fn acquire_process_lock(&self) -> Result<ProcessLockGuard> {
        if let Some(parent) = self.paths.lock.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|source| SettingsError::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
        }
        let file = open_private_rw(&self.paths.lock)?;
        file.lock_exclusive().map_err(|source| SettingsError::Io {
            path: self.paths.lock.clone(),
            source,
        })?;
        Ok(ProcessLockGuard { file })
    }
}

struct ProcessLockGuard {
    file: File,
}

impl Drop for ProcessLockGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn read_and_validate_document(path: &Path) -> Result<SettingsDocument> {
    let bytes = fs::read(path).map_err(|source| SettingsError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    parse_and_validate_bytes(&bytes)
}

fn parse_and_validate_bytes(bytes: &[u8]) -> Result<SettingsDocument> {
    // Inspect `schemaVersion` before strict `SettingsDocument` deserialization so that
    // future schema versions (which may contain unknown fields rejected by `deny_unknown_fields`)
    // deterministically return `UnsupportedSchemaVersion` rather than a generic JSON error.
    let raw: serde_json::Value = serde_json::from_slice(bytes)?;
    if let Some(ver) = raw.get("schemaVersion").and_then(serde_json::Value::as_u64) {
        if ver != SCHEMA_VERSION as u64 {
            return Err(SettingsError::UnsupportedSchemaVersion {
                found: ver.min(u32::MAX as u64) as u32,
                expected: SCHEMA_VERSION,
            });
        }
    }
    let doc: SettingsDocument = serde_json::from_value(raw)?;
    if doc.schema_version != SCHEMA_VERSION {
        return Err(SettingsError::UnsupportedSchemaVersion {
            found: doc.schema_version,
            expected: SCHEMA_VERSION,
        });
    }
    doc.validate()?;
    Ok(doc)
}

fn archive_corrupt_primary(primary: &Path) -> Result<PathBuf> {
    let bytes = fs::read(primary).map_err(|source| SettingsError::Io {
        path: primary.to_path_buf(),
        source,
    })?;
    let ts = Utc::now().timestamp_millis();
    let mut os = primary.as_os_str().to_os_string();
    os.push(format!(".corrupt.{ts}"));
    let mut dest = PathBuf::from(os);
    if dest.exists() {
        let mut alt = primary.as_os_str().to_os_string();
        alt.push(format!(".corrupt.{ts}.{}", Uuid::new_v4().simple()));
        dest = PathBuf::from(alt);
    }
    write_private_synced(&dest, &bytes)?;
    Ok(dest)
}

fn unique_temp_path(target: &Path) -> PathBuf {
    let pid = std::process::id();
    let suffix = Uuid::new_v4().simple();
    let mut os = target.as_os_str().to_os_string();
    os.push(format!(".tmp.{pid}.{suffix}"));
    PathBuf::from(os)
}

fn open_private_rw(path: &Path) -> Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path).map_err(|source| SettingsError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = file.metadata() {
            if (meta.permissions().mode() & 0o077) != 0 {
                file.set_permissions(fs::Permissions::from_mode(0o600))
                    .map_err(|source| SettingsError::Io {
                        path: path.to_path_buf(),
                        source,
                    })?;
            }
        }
    }
    Ok(file)
}

fn write_private_synced(path: &Path, data: &[u8]) -> Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path).map_err(|source| SettingsError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    file.write_all(data).map_err(|source| SettingsError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    file.sync_all().map_err(|source| SettingsError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

#[cfg(windows)]
fn atomic_replace_file(src: &Path, dst: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let src_wide: Vec<u16> = src
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_wide: Vec<u16> = dst
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: Both pointers are valid null-terminated UTF-16 buffers for the duration of the call.
    let ok = unsafe {
        MoveFileExW(
            src_wide.as_ptr(),
            dst_wide.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        return Err(SettingsError::Io {
            path: dst.to_path_buf(),
            source: std::io::Error::last_os_error(),
        });
    }
    Ok(())
}

#[cfg(not(windows))]
fn atomic_replace_file(src: &Path, dst: &Path) -> Result<()> {
    fs::rename(src, dst).map_err(|source| SettingsError::Io {
        path: dst.to_path_buf(),
        source,
    })?;
    if let Some(parent) = dst.parent() {
        if !parent.as_os_str().is_empty() {
            match File::open(parent) {
                Ok(dir) => {
                    if let Err(err) = dir.sync_all() {
                        eprintln!(
                            "[piulink-settings] WARN: failed to sync parent directory {}: {err}",
                            parent.display()
                        );
                    }
                }
                Err(err) => {
                    eprintln!(
                        "[piulink-settings] WARN: failed to open parent directory {} for sync: {err}",
                        parent.display()
                    );
                }
            }
        }
    }
    Ok(())
}
