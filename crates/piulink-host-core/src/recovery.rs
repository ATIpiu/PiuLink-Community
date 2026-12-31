//! Display & desktop recovery journal (`DisplayRecoveryJournal`).

use crate::config::atomic_write;
use crate::shared_text::local_data_dir;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowPlacementRecord {
    pub hwnd: u64,
    pub title: String,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub tid: u32,
    #[serde(default)]
    pub class_name: String,
    #[serde(default)]
    pub show_cmd: u32,
    #[serde(default)]
    pub flags: u32,
    #[serde(default)]
    pub normal_left: i32,
    #[serde(default)]
    pub normal_top: i32,
    #[serde(default)]
    pub normal_right: i32,
    #[serde(default)]
    pub normal_bottom: i32,
    #[serde(default)]
    pub monitor_device_path: Option<String>,
    #[serde(default)]
    pub monitor_work_left: i32,
    #[serde(default)]
    pub monitor_work_top: i32,
    #[serde(default)]
    pub monitor_work_right: i32,
    #[serde(default)]
    pub monitor_work_bottom: i32,
    #[serde(default)]
    pub dpi: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedMonitorMode {
    pub monitor_device_path: String,
    pub windows_name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_rate: u32,
    #[serde(default)]
    pub position_x: Option<i32>,
    #[serde(default)]
    pub position_y: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayRecoveryEntry {
    pub session_id: Uuid,
    pub started_at: String,
    pub physical_displays: Vec<String>,
    pub virtual_display_active: bool,
    pub window_placements: Vec<WindowPlacementRecord>,
    #[serde(default)]
    pub vdd_initially_enabled: Option<bool>,
    #[serde(default)]
    pub display_scales: Vec<(String, u32)>,
    #[serde(default)]
    pub super_screen_active: bool,
    /// Whether a virtual display was already active before Super Screen was entered.
    /// When true, exiting Super Screen must preserve the pre-existing virtual display.
    #[serde(default)]
    pub virtual_was_preexisting: bool,
    /// Immutable hardware monitor device path (`\\?\DISPLAY#...`) of the physical primary display
    /// before PiuLink mutated topology. Prevents KVM / dual-input monitors (e.g. 4K shared with Mac)
    /// from swapping primary/DPI onto the wrong `\\.\DISPLAYx` number.
    #[serde(default)]
    pub primary_monitor_path: Option<String>,
    /// Per-monitor DPI scales keyed by immutable hardware `monitor_device_path`.
    #[serde(default)]
    pub monitor_scales: Vec<(String, u32)>,
    /// Original physical monitor desktop modes (resolution + refresh rate) keyed by immutable
    /// hardware `monitor_device_path` (with `windows_name` fallback) before topology mutations.
    #[serde(default)]
    pub monitor_modes: Vec<SavedMonitorMode>,
    /// Number of consecutive failed `repair_desktop` attempts for this entry.
    /// After `MAX_FAULT_ATTEMPTS`, the entry is archived to `display-recovery-fault-<session>.json`.
    #[serde(default)]
    pub fault_attempts: u32,
}

pub const MAX_FAULT_ATTEMPTS: u32 = 3;
pub const MAX_DIAG_LOG_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayRepairReport {
    pub had_pending_journal: bool,
    pub restored_displays: Vec<String>,
    pub restored_windows: usize,
    pub virtual_display_cleared: bool,
    #[serde(default = "default_true")]
    pub succeeded: bool,
    #[serde(default)]
    pub deferred: bool,
    pub message: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone)]
pub struct DisplayRecoveryJournal {
    path: PathBuf,
}

impl Default for DisplayRecoveryJournal {
    fn default() -> Self {
        Self::new(
            local_data_dir()
                .join("PiuLink")
                .join("RustHost")
                .join("display-recovery.json"),
        )
    }
}

impl DisplayRecoveryJournal {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &PathBuf {
        &self.path
    }

    pub fn lock_path(&self) -> PathBuf {
        self.path.with_file_name("display-recovery.lock")
    }

    pub fn acquire_lock(&self) -> std::io::Result<JournalLockGuard> {
        acquire_journal_lock(&self.lock_path(), 200, std::time::Duration::from_millis(50))
    }

    pub fn try_acquire_lock(&self) -> std::io::Result<Option<JournalLockGuard>> {
        match acquire_journal_lock(&self.lock_path(), 1, std::time::Duration::from_millis(0)) {
            Ok(guard) => Ok(Some(guard)),
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn load_pending_unlocked(&self) -> Option<DisplayRecoveryEntry> {
        let bytes = fs::read(&self.path).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn save_unlocked(&self, entry: &DisplayRecoveryEntry) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(entry)?;
        atomic_write(&self.path, &bytes)?;
        Ok(())
    }

    fn clear_unlocked(&self) -> Result<()> {
        if self.path.exists() {
            fs::remove_file(&self.path)?;
        }
        Ok(())
    }

    /// Updates `super_screen_active` on the current pending journal entry under cross-process lock.
    pub fn set_super_screen_active(&self, active: bool) -> Result<bool> {
        let _lock = self.acquire_lock()?;
        let Some(mut entry) = self.load_pending_unlocked() else {
            return Ok(false);
        };
        if entry.super_screen_active == active {
            return Ok(true);
        }
        entry.super_screen_active = active;
        self.save_unlocked(&entry)?;
        self.append_diag_line(&format!(
            "SET_SUPER_SCREEN_ACTIVE session={} active={active}",
            entry.session_id
        ));
        Ok(true)
    }

    /// Writes a diagnostic copy of `entry` to `display-recovery-fault-<session_id>.json`
    /// without deleting the active `display-recovery.json`.
    fn write_fault_snapshot_unlocked(&self, entry: &DisplayRecoveryEntry) -> Result<PathBuf> {
        let archive_path = self
            .path
            .with_file_name(format!("display-recovery-fault-{}.json", entry.session_id));
        if let Some(parent) = archive_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(entry)?;
        atomic_write(&archive_path, &bytes)?;
        Ok(archive_path)
    }

    /// Archives a pending entry to `display-recovery-fault-<session_id>.json` and removes the active file.
    fn archive_fault_unlocked(&self, entry: &DisplayRecoveryEntry) -> Result<PathBuf> {
        let archive_path = self.write_fault_snapshot_unlocked(entry)?;
        self.clear_unlocked()?;
        Ok(archive_path)
    }

    /// If no active `display-recovery.json` exists, searches sibling `display-recovery-fault-*.json`
    /// files for the most recent valid entry that recorded a non-empty physical display baseline,
    /// restores it as the active pending journal (with `fault_attempts` reset to 0), and returns it.
    pub fn restore_pending_from_recent_fault_with_physical(
        &self,
    ) -> Result<Option<DisplayRecoveryEntry>> {
        let _lock = self.acquire_lock()?;
        if let Some(existing) = self.load_pending_unlocked() {
            return Ok(Some(existing));
        }
        let Some(parent) = self.path.parent() else {
            return Ok(None);
        };
        let Ok(read_dir) = fs::read_dir(parent) else {
            return Ok(None);
        };
        let mut best: Option<(Option<std::time::SystemTime>, DisplayRecoveryEntry)> = None;
        for item in read_dir.flatten() {
            let file_name = item.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if !name.starts_with("display-recovery-fault-") || !name.ends_with(".json") {
                continue;
            }
            let Ok(bytes) = fs::read(item.path()) else {
                continue;
            };
            let Ok(candidate) = serde_json::from_slice::<DisplayRecoveryEntry>(&bytes) else {
                continue;
            };
            let has_physical = !candidate.physical_displays.is_empty()
                || candidate.primary_monitor_path.is_some()
                || !candidate.monitor_modes.is_empty();
            if !has_physical {
                continue;
            }
            let modified = item.metadata().and_then(|m| m.modified()).ok();
            let replace = match &best {
                None => true,
                Some((best_mod, best_entry)) => {
                    (modified, &candidate.started_at) > (*best_mod, &best_entry.started_at)
                }
            };
            if replace {
                best = Some((modified, candidate));
            }
        }
        let Some((_, mut recovered)) = best else {
            return Ok(None);
        };
        recovered.fault_attempts = 0;
        self.save_unlocked(&recovered)?;
        self.append_diag_line(&format!(
            "RECOVERED_FROM_FAULT_ARCHIVE session={} primary={:?} phys={:?}",
            recovered.session_id, recovered.primary_monitor_path, recovered.physical_displays,
        ));
        Ok(Some(recovered))
    }

    pub fn begin_session(
        &self,
        physical_displays: Vec<String>,
        virtual_display_active: bool,
        window_placements: Vec<WindowPlacementRecord>,
    ) -> Result<DisplayRecoveryEntry> {
        self.begin_session_with_details(
            physical_displays,
            virtual_display_active,
            window_placements,
            None,
            Vec::new(),
            false,
        )
    }

    pub fn begin_session_with_details(
        &self,
        physical_displays: Vec<String>,
        virtual_display_active: bool,
        window_placements: Vec<WindowPlacementRecord>,
        vdd_initially_enabled: Option<bool>,
        display_scales: Vec<(String, u32)>,
        super_screen_active: bool,
    ) -> Result<DisplayRecoveryEntry> {
        self.begin_session_with_hardware_details(
            physical_displays,
            virtual_display_active,
            window_placements,
            vdd_initially_enabled,
            display_scales,
            super_screen_active,
            None,
            Vec::new(),
            Vec::new(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin_session_with_hardware_details(
        &self,
        physical_displays: Vec<String>,
        virtual_display_active: bool,
        window_placements: Vec<WindowPlacementRecord>,
        vdd_initially_enabled: Option<bool>,
        display_scales: Vec<(String, u32)>,
        super_screen_active: bool,
        primary_monitor_path: Option<String>,
        monitor_scales: Vec<(String, u32)>,
        monitor_modes: Vec<SavedMonitorMode>,
    ) -> Result<DisplayRecoveryEntry> {
        let _lock = self.acquire_lock()?;
        self.begin_session_with_hardware_details_unlocked(
            physical_displays,
            virtual_display_active,
            window_placements,
            vdd_initially_enabled,
            display_scales,
            super_screen_active,
            primary_monitor_path,
            monitor_scales,
            monitor_modes,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn begin_session_if_missing_with_hardware_details(
        &self,
        physical_displays: Vec<String>,
        virtual_display_active: bool,
        window_placements: Vec<WindowPlacementRecord>,
        vdd_initially_enabled: Option<bool>,
        display_scales: Vec<(String, u32)>,
        super_screen_active: bool,
        primary_monitor_path: Option<String>,
        monitor_scales: Vec<(String, u32)>,
        monitor_modes: Vec<SavedMonitorMode>,
    ) -> Result<Option<DisplayRecoveryEntry>> {
        let _lock = self.acquire_lock()?;
        if self.load_pending_unlocked().is_some() {
            return Ok(None);
        }
        let entry = self.begin_session_with_hardware_details_unlocked(
            physical_displays,
            virtual_display_active,
            window_placements,
            vdd_initially_enabled,
            display_scales,
            super_screen_active,
            primary_monitor_path,
            monitor_scales,
            monitor_modes,
        )?;
        Ok(Some(entry))
    }

    #[allow(clippy::too_many_arguments)]
    fn begin_session_with_hardware_details_unlocked(
        &self,
        physical_displays: Vec<String>,
        virtual_display_active: bool,
        window_placements: Vec<WindowPlacementRecord>,
        vdd_initially_enabled: Option<bool>,
        display_scales: Vec<(String, u32)>,
        super_screen_active: bool,
        primary_monitor_path: Option<String>,
        monitor_scales: Vec<(String, u32)>,
        monitor_modes: Vec<SavedMonitorMode>,
    ) -> Result<DisplayRecoveryEntry> {
        let entry = DisplayRecoveryEntry {
            session_id: Uuid::new_v4(),
            started_at: OffsetDateTime::now_utc()
                .format(&Rfc3339)
                .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string()),
            physical_displays,
            virtual_display_active,
            window_placements,
            vdd_initially_enabled,
            display_scales,
            super_screen_active,
            virtual_was_preexisting: vdd_initially_enabled == Some(true),
            primary_monitor_path,
            monitor_scales,
            monitor_modes,
            fault_attempts: 0,
        };
        self.save_unlocked(&entry)?;
        self.append_diag_line(&format!(
            "BEGIN session={} super_screen={} virtual={} vdd_init={:?} primary={:?} scales={:?} phys={:?}",
            entry.session_id,
            entry.super_screen_active,
            entry.virtual_display_active,
            entry.vdd_initially_enabled,
            entry.primary_monitor_path,
            entry.monitor_scales,
            entry.physical_displays,
        ));
        Ok(entry)
    }

    pub fn load_pending(&self) -> Option<DisplayRecoveryEntry> {
        let _lock = self.acquire_lock().ok()?;
        self.load_pending_unlocked()
    }

    pub fn clear(&self) -> Result<()> {
        let _lock = self.acquire_lock()?;
        self.clear_unlocked()
    }

    /// Clears the pending journal under cross-process lock only when its `session_id` matches.
    pub fn clear_if_session_matches(&self, expected_session_id: Uuid) -> Result<bool> {
        let _lock = self.acquire_lock()?;
        let Some(entry) = self.load_pending_unlocked() else {
            return Ok(false);
        };
        if entry.session_id != expected_session_id {
            return Ok(false);
        }
        self.clear_unlocked()?;
        Ok(true)
    }

    pub fn repair_desktop(&self) -> Result<DisplayRepairReport> {
        self.repair_desktop_with(crate::display_topology::restore_from_journal_entry)
    }

    pub(crate) fn repair_desktop_with(
        &self,
        restore: impl FnOnce(&DisplayRecoveryEntry) -> crate::display_topology::JournalRestoreOutcome,
    ) -> Result<DisplayRepairReport> {
        static REPAIR_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
        let _guard = REPAIR_LOCK
            .get_or_init(|| std::sync::Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _file_lock = self.acquire_lock()?;
        let Some(mut entry) = self.load_pending_unlocked() else {
            return Ok(DisplayRepairReport {
                had_pending_journal: false,
                restored_displays: Vec::new(),
                restored_windows: 0,
                virtual_display_cleared: false,
                succeeded: true,
                deferred: false,
                message: "No pending display recovery journal; desktop topology is clean."
                    .to_string(),
            });
        };

        self.append_diag_line(&format!(
            "REPAIR_START session={} attempt={} primary={:?} scales={:?} phys={:?}",
            entry.session_id,
            entry.fault_attempts + 1,
            entry.primary_monitor_path,
            entry.monitor_scales,
            entry.physical_displays,
        ));
        let outcome = restore(&entry);
        let restored_windows = outcome.restored_windows;
        let restored_displays = if outcome.physical_restored {
            entry.physical_displays.clone()
        } else {
            Vec::new()
        };
        let virtual_display_cleared = outcome.virtual_display_cleared;
        let expects_physical = !entry.physical_displays.is_empty()
            || entry.primary_monitor_path.is_some()
            || !entry.monitor_modes.is_empty();
        let awaiting_physical_restore = expects_physical && !outcome.physical_restored;
        let mut archived_path: Option<PathBuf> = None;
        if outcome.succeeded {
            self.clear_unlocked()?;
        } else {
            let next_attempts = entry.fault_attempts.saturating_add(1);
            if next_attempts >= MAX_FAULT_ATTEMPTS && awaiting_physical_restore {
                // The user's physical display(s) are still powered off / asleep / KVM-switched
                // away while the PC is on MttVDD or headless. NEVER delete `display-recovery.json`
                // here or a subsequent connection could overwrite the baseline with `physical: []`.
                let write_diag_copy = entry.fault_attempts < MAX_FAULT_ATTEMPTS;
                entry.fault_attempts = MAX_FAULT_ATTEMPTS;
                if write_diag_copy {
                    match self.write_fault_snapshot_unlocked(&entry) {
                        Ok(path) => {
                            self.append_diag_line(&format!(
                                "FAULT_SNAPSHOT_RETAINED session={} attempts={} path={}",
                                entry.session_id,
                                entry.fault_attempts,
                                path.display()
                            ));
                        }
                        Err(err) => {
                            self.append_diag_line(&format!(
                                "FAULT_SNAPSHOT_ERROR session={} error={err}",
                                entry.session_id
                            ));
                        }
                    }
                }
                if let Err(save_err) = self.save_unlocked(&entry) {
                    self.append_diag_line(&format!(
                        "SAVE_ERROR session={} attempts={} error={save_err}",
                        entry.session_id, entry.fault_attempts
                    ));
                    return Err(save_err);
                }
            } else if next_attempts >= MAX_FAULT_ATTEMPTS {
                entry.fault_attempts = next_attempts;
                match self.archive_fault_unlocked(&entry) {
                    Ok(path) => {
                        self.append_diag_line(&format!(
                            "FAULT_ARCHIVE session={} attempts={} path={}",
                            entry.session_id,
                            entry.fault_attempts,
                            path.display()
                        ));
                        archived_path = Some(path);
                    }
                    Err(err) => {
                        self.append_diag_line(&format!(
                            "FAULT_ARCHIVE_ERROR session={} error={err}",
                            entry.session_id
                        ));
                        if let Err(save_err) = self.save_unlocked(&entry) {
                            self.append_diag_line(&format!(
                                "SAVE_ERROR session={} attempts={} error={save_err}",
                                entry.session_id, entry.fault_attempts
                            ));
                            return Err(save_err);
                        }
                    }
                }
            } else {
                entry.fault_attempts = next_attempts;
                if let Err(save_err) = self.save_unlocked(&entry) {
                    self.append_diag_line(&format!(
                        "SAVE_ERROR session={} attempts={} error={save_err}",
                        entry.session_id, entry.fault_attempts
                    ));
                    return Err(save_err);
                }
            }
        }
        let deferred = !outcome.succeeded && awaiting_physical_restore && archived_path.is_none();
        if deferred {
            self.append_diag_line(&format!(
                "REPAIR_DEFERRED session={} reason=physical_monitor_absent virtual_cleared={} restored_windows={} attempts={} journal_kept=true",
                entry.session_id,
                virtual_display_cleared,
                restored_windows,
                entry.fault_attempts,
            ));
        }
        self.append_diag_line(&format!(
            "REPAIR_DONE session={} succeeded={} deferred={} physical_restored={} virtual_cleared={} restored_windows={} attempts={} journal_kept={} archived={}",
            entry.session_id,
            outcome.succeeded,
            deferred,
            outcome.physical_restored,
            virtual_display_cleared,
            restored_windows,
            entry.fault_attempts,
            !outcome.succeeded && archived_path.is_none(),
            archived_path.is_some(),
        ));

        let msg = if outcome.succeeded {
            if outcome.physical_restored {
                "Desktop recovery complete (physical display topology and windows restored)."
            } else {
                "Desktop recovery complete."
            }
        } else if archived_path.is_some() {
            "Desktop recovery failed after maximum retries; journal archived for diagnostics."
        } else if deferred {
            "Desktop recovery deferred (physical monitor powered off or absent); recovery journal retained."
        } else if outcome.physical_restored || virtual_display_cleared {
            "Desktop recovery partially succeeded; recovery journal retained for retry."
        } else {
            "Desktop recovery failed; recovery journal retained for retry."
        };
        Ok(DisplayRepairReport {
            had_pending_journal: true,
            restored_displays,
            restored_windows,
            virtual_display_cleared,
            succeeded: outcome.succeeded,
            deferred,
            message: msg.to_string(),
        })
    }

    pub fn append_diag_line(&self, line: &str) {
        let log_path = self.path.with_file_name("display-recovery.log");
        if let Some(parent) = log_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(meta) = fs::metadata(&log_path) {
            if meta.len() >= MAX_DIAG_LOG_BYTES {
                let rotated = self.path.with_file_name("display-recovery.log.1");
                if fs::rename(&log_path, &rotated).is_err() {
                    let _ = fs::remove_file(&rotated);
                    if fs::rename(&log_path, &rotated).is_err() {
                        let _ = fs::remove_file(&log_path);
                    }
                }
            }
        }
        let ts = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());
        if let Ok(mut f) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            use std::io::Write;
            let _ = writeln!(f, "[{ts}] {line}");
        }
    }
}

pub struct JournalLockGuard {
    #[cfg(windows)]
    _file: fs::File,
    #[cfg(not(windows))]
    path: PathBuf,
}

#[cfg(not(windows))]
impl Drop for JournalLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn acquire_journal_lock(
    lock_path: &std::path::Path,
    max_attempts: usize,
    retry_delay: std::time::Duration,
) -> std::io::Result<JournalLockGuard> {
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let attempts = max_attempts.max(1);
    #[cfg(not(windows))]
    let mut reclaimed_stale = false;
    let mut attempt = 0usize;
    while attempt < attempts {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            match fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .open(lock_path)
            {
                Ok(file) => return Ok(JournalLockGuard { _file: file }),
                Err(err) if matches!(err.raw_os_error(), Some(32) | Some(33)) => {
                    if attempt + 1 >= attempts {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::WouldBlock,
                            "display-recovery.lock is held by another process",
                        ));
                    }
                    if !retry_delay.is_zero() {
                        std::thread::sleep(retry_delay);
                    }
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
        #[cfg(not(windows))]
        {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(lock_path)
            {
                Ok(mut file) => {
                    use std::io::Write;
                    let _ = write!(file, "{}", std::process::id());
                    return Ok(JournalLockGuard {
                        path: lock_path.to_path_buf(),
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    if !reclaimed_stale && is_stale_lock_file(lock_path) {
                        reclaimed_stale = true;
                        let _ = fs::remove_file(lock_path);
                        continue;
                    }
                    if attempt + 1 >= attempts {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::WouldBlock,
                            "display-recovery.lock is held by another process",
                        ));
                    }
                    if !retry_delay.is_zero() {
                        std::thread::sleep(retry_delay);
                    }
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::WouldBlock,
        "display-recovery.lock is held by another process",
    ))
}

#[cfg(not(windows))]
fn is_stale_lock_file(lock_path: &std::path::Path) -> bool {
    const STALE_UNPARSEABLE_AGE: std::time::Duration = std::time::Duration::from_secs(60);

    if let Ok(content) = fs::read_to_string(lock_path) {
        let trimmed = content.trim();
        if let Ok(pid) = trimmed.parse::<u32>() {
            if pid > 0 {
                if pid == std::process::id() {
                    return false;
                }
                return !is_process_alive(pid);
            }
        }
    }

    fs::metadata(lock_path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|modified| std::time::SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age > STALE_UNPARSEABLE_AGE)
}

#[cfg(not(windows))]
fn is_process_alive(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        return std::path::Path::new(&format!("/proc/{pid}")).exists();
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        const ESRCH: i32 = 3;
        let rc = unsafe { kill(pid as i32, 0) };
        if rc == 0 {
            return true;
        }
        return std::io::Error::last_os_error().raw_os_error() != Some(ESRCH);
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupted_display_recovery_journal_recovers_gracefully() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-corrupt-recovery-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("display-recovery.json");
        let journal = DisplayRecoveryJournal::new(path.clone());

        for bad in ["", "{\"sessionId\":", "not-json"] {
            fs::write(&path, bad).unwrap();
            assert!(
                journal.load_pending().is_none(),
                "corrupted journal '{bad}' must return None"
            );
            let report = journal.repair_desktop().unwrap();
            assert!(!report.had_pending_journal);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovery_journal_round_trips_details_and_backwards_compatible_json() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-details-recovery-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("display-recovery.json");
        let journal = DisplayRecoveryJournal::new(path.clone());

        // Legacy JSON without new optional fields must deserialize cleanly.
        let legacy_json = serde_json::json!({
            "sessionId": Uuid::new_v4(),
            "startedAt": "2026-01-01T00:00:00Z",
            "physicalDisplays": ["\\\\.\\DISPLAY1"],
            "virtualDisplayActive": true,
            "windowPlacements": []
        });
        fs::write(&path, serde_json::to_vec(&legacy_json).unwrap()).unwrap();
        let loaded = journal.load_pending().expect("legacy entry should load");
        assert_eq!(loaded.vdd_initially_enabled, None);
        assert!(loaded.display_scales.is_empty());
        assert!(!loaded.super_screen_active);
        assert!(loaded.monitor_modes.is_empty());

        // Detailed session round-trip + repair_desktop clears journal.
        let entry = journal
            .begin_session_with_details(
                vec![r"\\.\DISPLAY1".to_string()],
                true,
                vec![WindowPlacementRecord {
                    hwnd: 0,
                    title: "Test".to_string(),
                    left: 10,
                    top: 20,
                    right: 810,
                    bottom: 620,
                    ..Default::default()
                }],
                Some(false),
                vec![(r"\\.\DISPLAY1".to_string(), 150)],
                true,
            )
            .unwrap();
        assert_eq!(entry.vdd_initially_enabled, Some(false));
        assert_eq!(entry.display_scales, vec![(r"\\.\DISPLAY1".to_string(), 150)]);
        assert!(entry.super_screen_active);

        let report = journal.repair_desktop_with(|entry| {
            assert_eq!(entry.window_placements.len(), 1);
            crate::display_topology::JournalRestoreOutcome {
                restored_windows: 1,
                physical_restored: true,
                virtual_display_cleared: true,
                succeeded: true,
            }
        }).unwrap();
        assert_eq!(report.restored_windows, 1);
        assert!(report.had_pending_journal);
        assert!(report.virtual_display_cleared);
        assert_eq!(report.restored_displays, vec![r"\\.\DISPLAY1".to_string()]);
        assert!(journal.load_pending().is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recovery_journal_round_trips_monitor_modes_and_handles_missing_field() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-modes-recovery-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("display-recovery.json");
        let journal = DisplayRecoveryJournal::new(path.clone());

        // Legacy JSON containing primaryMonitorPath + monitorScales but NO monitorModes.
        let legacy_json = serde_json::json!({
            "sessionId": Uuid::new_v4(),
            "startedAt": "2026-04-01T00:00:00Z",
            "physicalDisplays": ["\\\\.\\DISPLAY1", "\\\\.\\DISPLAY2"],
            "virtualDisplayActive": true,
            "windowPlacements": [],
            "vddInitiallyEnabled": false,
            "displayScales": [["\\\\.\\DISPLAY1", 150]],
            "superScreenActive": true,
            "virtualWasPreexisting": false,
            "primaryMonitorPath": "\\\\?\\DISPLAY#DELA1B2#4&1234",
            "monitorScales": [["\\\\?\\DISPLAY#DELA1B2#4&1234", 150]]
        });
        fs::write(&path, serde_json::to_vec(&legacy_json).unwrap()).unwrap();
        let loaded_legacy = journal.load_pending().expect("legacy JSON without monitorModes should deserialize");
        assert!(loaded_legacy.monitor_modes.is_empty());
        assert_eq!(
            loaded_legacy.primary_monitor_path.as_deref(),
            Some(r"\\?\DISPLAY#DELA1B2#4&1234")
        );

        // Full hardware details including monitor_modes round-trip cleanly with camelCase JSON.
        let modes = vec![
            SavedMonitorMode {
                monitor_device_path: r"\\?\DISPLAY#DELA1B2#4&1234".to_string(),
                windows_name: r"\\.\DISPLAY1".to_string(),
                width: 3840,
                height: 2160,
                refresh_rate: 144,
                position_x: Some(0),
                position_y: Some(0),
            },
            SavedMonitorMode {
                monitor_device_path: r"\\?\DISPLAY#AOC2701#4&5678".to_string(),
                windows_name: r"\\.\DISPLAY2".to_string(),
                width: 2560,
                height: 1440,
                refresh_rate: 165,
                position_x: Some(-2560),
                position_y: Some(0),
            },
        ];
        let entry = journal
            .begin_session_with_hardware_details(
                vec![r"\\.\DISPLAY1".to_string(), r"\\.\DISPLAY2".to_string()],
                true,
                vec![],
                Some(false),
                vec![(r"\\.\DISPLAY1".to_string(), 150)],
                true,
                Some(r"\\?\DISPLAY#DELA1B2#4&1234".to_string()),
                vec![
                    (r"\\?\DISPLAY#DELA1B2#4&1234".to_string(), 150),
                    (r"\\?\DISPLAY#AOC2701#4&5678".to_string(), 100),
                ],
                modes.clone(),
            )
            .unwrap();
        assert_eq!(entry.monitor_modes, modes);

        // Verify camelCase JSON wire format.
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"monitorModes\""));
        assert!(raw.contains("\"monitorDevicePath\""));
        assert!(raw.contains("\"windowsName\""));
        assert!(raw.contains("\"refreshRate\""));

        let reloaded = journal.load_pending().expect("saved entry should reload");
        assert_eq!(reloaded.monitor_modes, modes);
        assert_eq!(reloaded.primary_monitor_path, entry.primary_monitor_path);
        assert_eq!(reloaded.monitor_scales, entry.monitor_scales);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_desktop_preserves_journal_on_failure_and_reports_real_window_count() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-truthful-recovery-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("display-recovery.json");
        let journal = DisplayRecoveryJournal::new(path);

        let placements = vec![
            WindowPlacementRecord {
                hwnd: 1,
                title: "Window A".to_string(),
                left: 0,
                top: 0,
                right: 800,
                bottom: 600,
                ..Default::default()
            },
            WindowPlacementRecord {
                hwnd: 2,
                title: "Window B".to_string(),
                left: 100,
                top: 100,
                right: 900,
                bottom: 700,
                ..Default::default()
            },
        ];
        journal
            .begin_session_with_details(
                vec![r"\\.\DISPLAY1".to_string()],
                true,
                placements,
                Some(false),
                vec![],
                true,
            )
            .unwrap();

        // Failed restoration must NOT clear journal and must NOT fabricate restored_windows.
        let failed = journal
            .repair_desktop_with(|_| crate::display_topology::JournalRestoreOutcome {
                restored_windows: 0,
                physical_restored: false,
                virtual_display_cleared: false,
                succeeded: false,
            })
            .unwrap();
        assert!(failed.had_pending_journal);
        assert!(!failed.succeeded);
        assert_eq!(failed.restored_windows, 0);
        assert!(failed.restored_displays.is_empty());
        assert!(!failed.virtual_display_cleared);
        assert!(
            journal.load_pending().is_some(),
            "failed recovery must retain journal for retry"
        );

        // Partial restoration (physical restored, virtual still stuck) must also retain journal.
        let partial = journal
            .repair_desktop_with(|_| crate::display_topology::JournalRestoreOutcome {
                restored_windows: 1,
                physical_restored: true,
                virtual_display_cleared: false,
                succeeded: false,
            })
            .unwrap();
        assert!(!partial.succeeded);
        assert_eq!(partial.restored_windows, 1);
        assert_eq!(partial.restored_displays, vec![r"\\.\DISPLAY1".to_string()]);
        assert!(!partial.virtual_display_cleared);
        assert!(journal.load_pending().is_some());

        // Full success clears journal and still reports real restored_windows (0 here, not 2).
        let ok = journal
            .repair_desktop_with(|_| crate::display_topology::JournalRestoreOutcome {
                restored_windows: 0,
                physical_restored: true,
                virtual_display_cleared: true,
                succeeded: true,
            })
            .unwrap();
        assert!(ok.succeeded);
        assert_eq!(ok.restored_windows, 0);
        assert!(ok.virtual_display_cleared);
        assert!(journal.load_pending().is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cross_process_lock_blocks_concurrent_acquire_and_releases_on_drop() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-lock-recovery-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let journal = DisplayRecoveryJournal::new(dir.join("display-recovery.json"));

        {
            let guard = journal.try_acquire_lock().unwrap();
            assert!(guard.is_some(), "initial lock acquire should succeed");
            let second = journal.try_acquire_lock().unwrap();
            assert!(second.is_none(), "second lock acquire while held must return None");
        }

        let after_drop = journal.try_acquire_lock().unwrap();
        assert!(after_drop.is_some(), "lock must be acquirable again after drop");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_desktop_archives_fault_journal_after_max_attempts_only_when_physical_is_safe() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-fault-archive-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("display-recovery.json");
        let journal = DisplayRecoveryJournal::new(path);

        // 1. Physical display IS restored (or none expected), but virtual teardown keeps failing:
        //    after MAX_FAULT_ATTEMPTS, journal archives and clears so future sessions aren't stuck.
        let entry = journal
            .begin_session_with_details(
                vec![r"\\.\DISPLAY1".to_string()],
                true,
                vec![],
                Some(false),
                vec![],
                true,
            )
            .unwrap();

        let non_physical_fail = crate::display_topology::JournalRestoreOutcome {
            restored_windows: 0,
            physical_restored: true,
            virtual_display_cleared: false,
            succeeded: false,
        };

        for expected_attempt in 1..MAX_FAULT_ATTEMPTS {
            let report = journal.repair_desktop_with(|_| non_physical_fail).unwrap();
            assert!(!report.succeeded);
            let pending = journal
                .load_pending()
                .expect("journal should remain pending before max attempts");
            assert_eq!(pending.fault_attempts, expected_attempt);
        }

        let final_report = journal.repair_desktop_with(|_| non_physical_fail).unwrap();
        assert!(!final_report.succeeded);
        assert!(
            journal.load_pending().is_none(),
            "journal must be archived after max attempts once physical display is already restored"
        );
        let archive_path = dir.join(format!("display-recovery-fault-{}.json", entry.session_id));
        assert!(archive_path.exists(), "fault archive file must exist");
        let archived: DisplayRecoveryEntry =
            serde_json::from_slice(&fs::read(&archive_path).unwrap()).unwrap();
        assert_eq!(archived.fault_attempts, MAX_FAULT_ATTEMPTS);

        // 2. Physical display expected (`DISPLAY1` / `primary_monitor_path`) AND NOT YET RESTORED
        //    (`physical_restored: false`, e.g. monitor powered off or KVM-switched while on VDD):
        //    MUST NOT delete `display-recovery.json` even after MAX_FAULT_ATTEMPTS+ retries!
        let offline_entry = journal
            .begin_session_with_hardware_details(
                vec![r"\\.\DISPLAY1".to_string()],
                true,
                vec![],
                Some(false),
                vec![],
                true,
                Some(r"\\?\DISPLAY#DELA1B2#4&1234".to_string()),
                vec![(r"\\?\DISPLAY#DELA1B2#4&1234".to_string(), 150)],
                vec![],
            )
            .unwrap();
        let physical_offline_fail = crate::display_topology::JournalRestoreOutcome {
            restored_windows: 0,
            physical_restored: false,
            virtual_display_cleared: false,
            succeeded: false,
        };
        for _ in 0..(MAX_FAULT_ATTEMPTS + 2) {
            let report = journal
                .repair_desktop_with(|_| physical_offline_fail)
                .unwrap();
            assert!(!report.succeeded);
        }
        let retained = journal
            .load_pending()
            .expect("journal MUST stay on disk while physical display restoration is still pending");
        assert_eq!(retained.session_id, offline_entry.session_id);
        assert_eq!(retained.fault_attempts, MAX_FAULT_ATTEMPTS);
        let diag_snapshot = dir.join(format!(
            "display-recovery-fault-{}.json",
            offline_entry.session_id
        ));
        assert!(
            diag_snapshot.exists(),
            "diagnostic fault snapshot should still be written without deleting active journal"
        );

        // When the physical monitor wakes back up later, recovery completes and clears the journal.
        let woke_report = journal
            .repair_desktop_with(|_| crate::display_topology::JournalRestoreOutcome {
                restored_windows: 0,
                physical_restored: true,
                virtual_display_cleared: true,
                succeeded: true,
            })
            .unwrap();
        assert!(woke_report.succeeded);
        assert!(journal.load_pending().is_none());

        // 3. `restore_pending_from_recent_fault_with_physical` rescues the physical baseline from
        //    an archived fault file if `display-recovery.json` was missing.
        let rescued = journal
            .restore_pending_from_recent_fault_with_physical()
            .unwrap()
            .expect("should rescue recent fault archive containing physical displays");
        assert_eq!(rescued.fault_attempts, 0);
        assert!(!rescued.physical_displays.is_empty());
        assert_eq!(journal.load_pending().unwrap().session_id, rescued.session_id);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_pending_serializes_with_active_journal_lock() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-locked-load-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let journal = DisplayRecoveryJournal::new(dir.join("display-recovery.json"));
        journal
            .begin_session(vec![r"\\.\DISPLAY1".to_string()], true, vec![])
            .unwrap();

        let journal_reader = journal.clone();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let repair_thread = std::thread::spawn(move || {
            journal
                .repair_desktop_with(|_| {
                    let _ = entered_tx.send(());
                    let _ = release_rx.recv();
                    crate::display_topology::JournalRestoreOutcome {
                        restored_windows: 0,
                        physical_restored: true,
                        virtual_display_cleared: true,
                        succeeded: true,
                    }
                })
                .unwrap();
        });
        entered_rx.recv().unwrap();

        let (read_done_tx, read_done_rx) = std::sync::mpsc::channel();
        let reader_thread = std::thread::spawn(move || {
            let pending = journal_reader.load_pending();
            let _ = read_done_tx.send(pending);
        });
        // While `repair_desktop_with` holds the lock, `load_pending()` must block rather than read stale pre-clear JSON.
        assert!(
            read_done_rx
                .recv_timeout(std::time::Duration::from_millis(80))
                .is_err()
        );
        release_tx.send(()).unwrap();
        repair_thread.join().unwrap();
        reader_thread.join().unwrap();
        let observed_after_repair = read_done_rx.recv().unwrap();
        assert!(
            observed_after_repair.is_none(),
            "concurrent reader must observe post-repair cleared journal"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn diag_log_rotates_to_dot_one_and_set_super_screen_active_persists() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-diag-rotate-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("display-recovery.json");
        let journal = DisplayRecoveryJournal::new(path);

        let log_path = dir.join("display-recovery.log");
        fs::write(&log_path, vec![b'x'; (MAX_DIAG_LOG_BYTES as usize) + 16]).unwrap();
        journal.append_diag_line("ROTATED_MARKER");
        let rotated = dir.join("display-recovery.log.1");
        assert!(rotated.exists(), "oversized log must rotate to .1");
        assert!(fs::read_to_string(&log_path)
            .unwrap()
            .contains("ROTATED_MARKER"));

        journal
            .begin_session_with_details(
                vec![r"\\.\DISPLAY1".to_string()],
                true,
                vec![],
                Some(false),
                vec![],
                true,
            )
            .unwrap();
        assert!(journal.load_pending().unwrap().super_screen_active);
        assert!(journal.set_super_screen_active(false).unwrap());
        assert!(!journal.load_pending().unwrap().super_screen_active);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_desktop_marks_deferred_and_logs_repair_deferred_when_physical_monitor_absent() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-deferred-recovery-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("display-recovery.json");
        let journal = DisplayRecoveryJournal::new(path);

        journal
            .begin_session_with_details(
                vec![r"\\.\DISPLAY1".to_string()],
                true,
                vec![],
                Some(false),
                vec![],
                false,
            )
            .unwrap();

        let report = journal
            .repair_desktop_with(|_| crate::display_topology::JournalRestoreOutcome {
                restored_windows: 0,
                physical_restored: false,
                virtual_display_cleared: false,
                succeeded: false,
            })
            .unwrap();

        assert!(report.had_pending_journal);
        assert!(!report.succeeded);
        assert!(report.deferred);
        assert!(report.message.contains("deferred"));
        assert!(
            journal.load_pending().is_some(),
            "journal must be retained while physical monitor is absent"
        );
        let log = fs::read_to_string(dir.join("display-recovery.log")).unwrap();
        assert!(log.contains("REPAIR_DEFERRED"));
        assert!(log.contains("reason=physical_monitor_absent"));

        let _ = fs::remove_dir_all(&dir);
    }
}
