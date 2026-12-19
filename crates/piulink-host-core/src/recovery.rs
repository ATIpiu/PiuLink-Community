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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowPlacementRecord {
    pub hwnd: u64,
    pub title: String,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedMonitorMode {
    pub monitor_device_path: String,
    pub windows_name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_rate: u32,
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayRepairReport {
    pub had_pending_journal: bool,
    pub restored_displays: Vec<String>,
    pub restored_windows: usize,
    pub virtual_display_cleared: bool,
    #[serde(default = "default_true")]
    pub succeeded: bool,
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
        };
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(&entry)?;
        atomic_write(&self.path, &bytes)?;
        self.append_diag_line(&format!(
            "BEGIN super_screen={} virtual={} vdd_init={:?} primary={:?} scales={:?} phys={:?}",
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
        let bytes = fs::read(&self.path).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn clear(&self) -> Result<()> {
        if self.path.exists() {
            fs::remove_file(&self.path)?;
        }
        Ok(())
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
        let Some(entry) = self.load_pending() else {
            return Ok(DisplayRepairReport {
                had_pending_journal: false,
                restored_displays: Vec::new(),
                restored_windows: 0,
                virtual_display_cleared: false,
                succeeded: true,
                message: "No pending display recovery journal; desktop topology is clean."
                    .to_string(),
            });
        };

        self.append_diag_line(&format!(
            "REPAIR_START primary={:?} scales={:?} phys={:?}",
            entry.primary_monitor_path, entry.monitor_scales, entry.physical_displays,
        ));
        let outcome = restore(&entry);
        let restored_windows = outcome.restored_windows;
        let restored_displays = if outcome.physical_restored {
            entry.physical_displays.clone()
        } else {
            Vec::new()
        };
        let virtual_display_cleared = outcome.virtual_display_cleared;
        if outcome.succeeded {
            self.clear()?;
        }
        self.append_diag_line(&format!(
            "REPAIR_DONE succeeded={} physical_restored={} virtual_cleared={} restored_windows={} journal_kept={}",
            outcome.succeeded,
            outcome.physical_restored,
            virtual_display_cleared,
            restored_windows,
            !outcome.succeeded,
        ));

        let msg = if outcome.succeeded {
            if outcome.physical_restored {
                "Desktop recovery complete (physical display topology and windows restored)."
            } else {
                "Desktop recovery complete."
            }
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
            message: msg.to_string(),
        })
    }

    fn append_diag_line(&self, line: &str) {
        let log_path = self.path.with_file_name("display-recovery.log");
        if let Ok(meta) = fs::metadata(&log_path) {
            if meta.len() > 64 * 1024 {
                let _ = fs::remove_file(&log_path);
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
            },
            SavedMonitorMode {
                monitor_device_path: r"\\?\DISPLAY#AOC2701#4&5678".to_string(),
                windows_name: r"\\.\DISPLAY2".to_string(),
                width: 2560,
                height: 1440,
                refresh_rate: 165,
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
            },
            WindowPlacementRecord {
                hwnd: 2,
                title: "Window B".to_string(),
                left: 100,
                top: 100,
                right: 900,
                bottom: 700,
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
}
