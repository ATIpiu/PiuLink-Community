//! Modular Companion `auto-fit-stream` handler, Windows DPI sync, and
//! multi-client `resize_owner` lease arbitration.

use super::context::CompanionContext;
use super::types::CompanionDisplay;
use crate::display_topology::{
    resize_display_mode_ephemeral, set_display_scale,
    snapshot_physical_recovery_if_missing_checked, DPI_SCALE_PERCENTS,
};
use crate::virtual_devices::{ensure_vdd_custom_mode, get_vdd_monitor_count, set_vdd_monitor_count};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Lease duration for the client that currently owns dynamic desktop resizing
/// when multiple clients are concurrently viewing the same display (`active_readers > 1`).
pub const RESIZE_OWNER_LEASE_TTL: Duration = Duration::from_secs(60);

/// Tracks which streaming session currently owns dynamic resolution arbitration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ResizeOwnerLease {
    pub session_id: String,
    pub peer_fp: String,
    pub expires_at: Instant,
}

/// Result of multi-client `resize_owner` lease arbitration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResizeArbitrationOutcome {
    /// Caller acquired or renewed the resize lease and may resize the display.
    Granted,
    /// Another active session holds the lease while `active_readers > 1`.
    MultiClientLocked { owner_session_id: String },
}

/// Arbitrates dynamic resolution ownership when `active_readers > 1`.
///
/// - If `active_readers <= 1`, the caller always acquires/refreshes the lease.
/// - If `active_readers > 1` and an unexpired lease is held by another session/peer,
///   returns `MultiClientLocked` so concurrent viewers do not fight over desktop size.
pub(super) fn arbitrate_resize_owner(
    slot: &Mutex<Option<ResizeOwnerLease>>,
    session_id: &str,
    peer_fp: &str,
    active_readers: usize,
    now: Instant,
) -> ResizeArbitrationOutcome {
    let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
    if active_readers > 1 {
        if let Some(existing) = guard.as_ref() {
            let same_owner = existing.session_id.eq_ignore_ascii_case(session_id)
                && existing.peer_fp.eq_ignore_ascii_case(peer_fp);
            if existing.expires_at > now && !same_owner {
                return ResizeArbitrationOutcome::MultiClientLocked {
                    owner_session_id: existing.session_id.clone(),
                };
            }
        }
    }
    *guard = Some(ResizeOwnerLease {
        session_id: session_id.to_string(),
        peer_fp: peer_fp.to_string(),
        expires_at: now + RESIZE_OWNER_LEASE_TTL,
    });
    ResizeArbitrationOutcome::Granted
}

/// Clamps a client-reported DPI percentage (`100..=300`) and snaps it to the
/// closest Windows DPI scale step supported by `set_display_scale`.
pub fn normalize_dpi_percent(client_dpi_percent: u16) -> u32 {
    let clamped = u32::from(client_dpi_percent.clamp(100, 300));
    DPI_SCALE_PERCENTS
        .iter()
        .copied()
        .filter(|&step| (100..=300).contains(&step))
        .min_by_key(|&step| step.abs_diff(clamped))
        .unwrap_or(100)
}

/// Selects the closest supported mode on a physical display when exact
/// arbitrary window dimensions are not in its EDID mode table.
pub fn select_closest_display_mode(
    target: &CompanionDisplay,
    req_w: u32,
    req_h: u32,
) -> Option<(u32, u32, u32)> {
    if target.modes.is_empty() {
        return None;
    }
    let target_aspect = req_w.max(1) as f64 / req_h.max(1) as f64;
    let target_area = (req_w.max(1) as f64) * (req_h.max(1) as f64);
    target
        .modes
        .iter()
        .filter(|m| m.width >= 640 && m.height >= 360)
        .min_by(|a, b| {
            let a_exact = a.width == req_w && a.height == req_h;
            let b_exact = b.width == req_w && b.height == req_h;
            if a_exact != b_exact {
                return if a_exact {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Greater
                };
            }
            let a_asp = (a.width as f64 / a.height.max(1) as f64 - target_aspect).abs();
            let b_asp = (b.width as f64 / b.height.max(1) as f64 - target_aspect).abs();
            let a_area = ((a.width as f64 * a.height as f64) - target_area).abs() / target_area;
            let b_area = ((b.width as f64 * b.height as f64) - target_area).abs() / target_area;
            let a_score = a_asp * 4.0 + a_area;
            let b_score = b_asp * 4.0 + b_area;
            a_score
                .partial_cmp(&b_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|m| (m.width, m.height, m.fps.max(60)))
}

/// Outcome of `handle_auto_fit_stream`.
pub(super) struct AutoFitOutcome {
    pub resize_kind: &'static str,
    pub active_override: Option<(u32, u32, u32)>,
    pub encoded_video: Option<(u32, u32, u32)>,
    pub applied_dpi_percent: Option<u32>,
}

/// Executes the Companion `auto-fit-stream` action:
/// 1. Arbitrates `resize_owner` when `active_readers > 1`.
/// 2. Switches virtual/physical display resolution via `CDS_FULLSCREEN`
///    (injecting custom VDD mode if needed, or falling back to closest physical mode).
/// 3. Syncs Windows display DPI (`100%..=300%`) when `client_dpi_percent` is provided.
/// 4. Notifies `stream_admin::live_video_mode` so the encoder hot-reconfigures.
pub(super) fn handle_auto_fit_stream(
    ctx: &CompanionContext,
    session_id: &str,
    peer_fp: Option<&str>,
    target: &CompanionDisplay,
    req_w: u32,
    req_h: u32,
    req_fps: Option<u32>,
    client_dpi_percent: Option<u16>,
    _fullscreen: bool,
) -> Result<AutoFitOutcome, (&'static str, u16)> {
    let host_fp = Some(ctx.host_fingerprint.as_str());
    let active_readers = ctx
        .get_stream_state()
        .map(|state| state.active_streams as usize)
        .unwrap_or(1);

    let owner_fp = peer_fp.unwrap_or("");
    if let ResizeArbitrationOutcome::MultiClientLocked { .. } = arbitrate_resize_owner(
        &ctx.resize_owner,
        session_id,
        owner_fp,
        active_readers,
        Instant::now(),
    ) {
        let current_video = peer_fp.and_then(|fp| {
            crate::stream_admin::live_video_mode(host_fp, session_id, fp, None).ok()
        });
        return Ok(AutoFitOutcome {
            resize_kind: "multi_client_locked",
            active_override: None,
            encoded_video: current_video,
            applied_dpi_percent: None,
        });
    }

    let aligned_w = (req_w & !1).clamp(640, 8192);
    let aligned_h = (req_h & !1).clamp(360, 8192);

    if !target.is_virtual {
        let _ = snapshot_physical_recovery_if_missing_checked(ctx.recovery.as_ref());
    }

    let (resize_kind, applied_mode) = if target.is_virtual {
        match resize_display_mode_ephemeral(&target.windows_name, aligned_w, aligned_h, req_fps) {
            Ok(applied) => ("virtual-exact", applied),
            Err(_) => {
                // Inject the custom mode into vdd_settings.xml and refresh MttVDD once.
                if matches!(ensure_vdd_custom_mode(aligned_w, aligned_h, req_fps), Ok(true)) {
                    if let Some(count) = get_vdd_monitor_count().filter(|&c| c > 0) {
                        let _ = set_vdd_monitor_count(count);
                    }
                }
                match resize_display_mode_ephemeral(
                    &target.windows_name,
                    aligned_w,
                    aligned_h,
                    req_fps,
                ) {
                    Ok(applied) => ("virtual-custom", applied),
                    Err(_) => {
                        let fallback = select_closest_display_mode(target, aligned_w, aligned_h)
                            .unwrap_or((target.width, target.height, target.refresh_rate.max(60)));
                        let applied = resize_display_mode_ephemeral(
                            &target.windows_name,
                            fallback.0,
                            fallback.1,
                            req_fps,
                        )
                        .unwrap_or(fallback);
                        ("virtual-closest", applied)
                    }
                }
            }
        }
    } else {
        match resize_display_mode_ephemeral(&target.windows_name, aligned_w, aligned_h, None) {
            Ok(applied) => ("physical-exact", applied),
            Err(_) => {
                let fallback = select_closest_display_mode(target, aligned_w, aligned_h)
                    .unwrap_or((target.width, target.height, target.refresh_rate.max(60)));
                let applied = resize_display_mode_ephemeral(
                    &target.windows_name,
                    fallback.0,
                    fallback.1,
                    None,
                )
                .unwrap_or((target.width, target.height, target.refresh_rate.max(60)));
                ("physical-closest", applied)
            }
        }
    };

    let applied_dpi_percent = client_dpi_percent.and_then(|pct| {
        let normalized = normalize_dpi_percent(pct);
        match set_display_scale(&target.windows_name, normalized) {
            Ok(true) => Some(normalized),
            Ok(false) | Err(_) => None,
        }
    });

    let encoded_video = if let Some(fp) = peer_fp {
        let target_fps = req_fps.unwrap_or(applied_mode.2.max(60));
        crate::stream_admin::live_video_mode(
            host_fp,
            session_id,
            fp,
            Some((applied_mode.0 & !1, applied_mode.1 & !1, target_fps)),
        )
        .ok()
    } else {
        None
    };

    Ok(AutoFitOutcome {
        resize_kind,
        active_override: Some(applied_mode),
        encoded_video,
        applied_dpi_percent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion::types::{CompanionBounds, CompanionDisplayMode};

    fn sample_display(modes: Vec<(u32, u32, u32)>) -> CompanionDisplay {
        CompanionDisplay {
            device_id: "DISP1".into(),
            windows_name: r"\\.\DISPLAY1".into(),
            capture_index: 0,
            name: "Test Monitor".into(),
            width: 1920,
            height: 1080,
            refresh_rate: 60,
            scale_percent: Some(100),
            scale_options: vec![100, 125, 150, 200],
            is_primary: true,
            is_virtual: false,
            is_selected: true,
            bounds: Some(CompanionBounds {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            }),
            modes: modes
                .into_iter()
                .map(|(width, height, fps)| CompanionDisplayMode { width, height, fps })
                .collect(),
            session_output_key: None,
        }
    }

    #[test]
    fn dpi_percent_normalizes_to_supported_windows_steps() {
        assert_eq!(normalize_dpi_percent(50), 100);
        assert_eq!(normalize_dpi_percent(100), 100);
        assert_eq!(normalize_dpi_percent(120), 125);
        assert_eq!(normalize_dpi_percent(148), 150);
        assert_eq!(normalize_dpi_percent(195), 200);
        assert_eq!(normalize_dpi_percent(290), 300);
        assert_eq!(normalize_dpi_percent(500), 300);
    }

    #[test]
    fn resize_owner_arbitration_blocks_competing_clients_when_multi_reader() {
        let slot = Mutex::new(None);
        let t0 = Instant::now();

        // Single reader: client A acquires lease.
        assert_eq!(
            arbitrate_resize_owner(&slot, "sess-a", "fp-a", 1, t0),
            ResizeArbitrationOutcome::Granted
        );

        // Two readers: client B is locked out while A's lease is active.
        assert_eq!(
            arbitrate_resize_owner(&slot, "sess-b", "fp-b", 2, t0 + Duration::from_secs(5)),
            ResizeArbitrationOutcome::MultiClientLocked {
                owner_session_id: "sess-a".into()
            }
        );

        // Client A can still renew its own lease while active_readers == 2.
        assert_eq!(
            arbitrate_resize_owner(&slot, "sess-a", "fp-a", 2, t0 + Duration::from_secs(10)),
            ResizeArbitrationOutcome::Granted
        );

        // Once A's lease expires, client B may take ownership.
        assert_eq!(
            arbitrate_resize_owner(
                &slot,
                "sess-b",
                "fp-b",
                2,
                t0 + Duration::from_secs(10) + RESIZE_OWNER_LEASE_TTL + Duration::from_secs(1),
            ),
            ResizeArbitrationOutcome::Granted
        );

        // Dropping back to 1 reader always grants ownership to the sole reader.
        assert_eq!(
            arbitrate_resize_owner(&slot, "sess-c", "fp-c", 1, t0 + Duration::from_secs(12)),
            ResizeArbitrationOutcome::Granted
        );
    }

    #[test]
    fn closest_physical_mode_prefers_exact_then_aspect_ratio() {
        let disp = sample_display(vec![
            (1920, 1080, 60),
            (2560, 1440, 144),
            (2560, 1600, 60),
            (3440, 1440, 120),
        ]);
        assert_eq!(
            select_closest_display_mode(&disp, 2560, 1600),
            Some((2560, 1600, 60))
        );
        // 16:10 laptop window picks 2560x1600 over 2560x1440.
        assert_eq!(
            select_closest_display_mode(&disp, 2500, 1562),
            Some((2560, 1600, 60))
        );
        // 21:9 ultrawide picks 3440x1440.
        assert_eq!(
            select_closest_display_mode(&disp, 3200, 1340),
            Some((3440, 1440, 120))
        );
    }
}
