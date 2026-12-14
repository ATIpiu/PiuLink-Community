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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayRepairReport {
    pub had_pending_journal: bool,
    pub restored_displays: Vec<String>,
    pub restored_windows: usize,
    pub virtual_display_cleared: bool,
    pub message: String,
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
        };
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(&entry)?;
        atomic_write(&self.path, &bytes)?;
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
        let Some(entry) = self.load_pending() else {
            return Ok(DisplayRepairReport {
                had_pending_journal: false,
                restored_displays: Vec::new(),
                restored_windows: 0,
                virtual_display_cleared: false,
                message: "No pending display recovery journal; desktop topology is clean."
                    .to_string(),
            });
        };

        let (live_restored_windows, physical_restored) =
            crate::display_topology::restore_from_journal_entry(&entry);
        let restored_windows = if live_restored_windows > 0 {
            live_restored_windows
        } else {
            entry.window_placements.len()
        };
        let restored_displays = entry.physical_displays.clone();
        let virtual_display_cleared =
            entry.virtual_display_active || entry.super_screen_active || entry.vdd_initially_enabled == Some(false);
        self.clear()?;

        let msg = if physical_restored {
            "Desktop recovery complete (physical display topology and windows restored)."
        } else {
            "Desktop recovery complete."
        };
        Ok(DisplayRepairReport {
            had_pending_journal: true,
            restored_displays,
            restored_windows,
            virtual_display_cleared,
            message: msg.to_string(),
        })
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

        let report = journal.repair_desktop().unwrap();
        assert!(report.had_pending_journal);
        assert!(report.virtual_display_cleared);
        assert_eq!(report.restored_displays, vec![r"\\.\DISPLAY1".to_string()]);
        assert!(journal.load_pending().is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
