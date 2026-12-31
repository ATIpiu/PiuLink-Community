//! Modular Companion `auto-fit-stream` handler, Windows DPI sync, and
//! multi-client `resize_owner` lease arbitration.

use super::context::CompanionContext;
use super::types::CompanionDisplay;
use crate::display_topology::{
    get_display_scale, resize_display_mode_ephemeral, set_display_scale, DPI_SCALE_PERCENTS,
};
use crate::virtual_devices::{inject_vdd_dynamic_custom_mode, refresh_vdd_display_modes};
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

/// Aspect-ratio delta threshold beyond which a free-window resolution on a
/// virtual display triggers dynamic custom mode injection into `vdd_settings.xml`.
pub const DYNAMIC_MODE_ASPECT_THRESHOLD: f64 = 0.04;

/// Relative width/height dimension delta threshold beyond which a free-window
/// resolution on a virtual display triggers dynamic custom mode injection.
pub const DYNAMIC_MODE_DIM_THRESHOLD: f64 = 0.08;

/// Returns `true` when `(aligned_w, aligned_h)` differs beyond threshold in
/// aspect ratio or dimensions from all currently available modes on `target`,
/// indicating a non-standard free-window size that warrants dynamic injection
/// into `vdd_settings.xml` (on virtual displays).
pub fn needs_dynamic_custom_mode(target: &CompanionDisplay, aligned_w: u32, aligned_h: u32) -> bool {
    if target
        .modes
        .iter()
        .any(|m| m.width == aligned_w && m.height == aligned_h)
    {
        return false;
    }
    let Some((cw, ch, _)) = select_closest_display_mode(target, aligned_w, aligned_h) else {
        return true;
    };
    let req_aspect = aligned_w.max(1) as f64 / aligned_h.max(1) as f64;
    let closest_aspect = cw.max(1) as f64 / ch.max(1) as f64;
    let aspect_diff = (closest_aspect - req_aspect).abs();
    let width_diff = (cw as f64 - aligned_w as f64).abs() / aligned_w.max(1) as f64;
    let height_diff = (ch as f64 - aligned_h as f64).abs() / aligned_h.max(1) as f64;
    aspect_diff > DYNAMIC_MODE_ASPECT_THRESHOLD
        || width_diff > DYNAMIC_MODE_DIM_THRESHOLD
        || height_diff > DYNAMIC_MODE_DIM_THRESHOLD
}

/// Core display-resize dispatch for `auto-fit-stream`, parameterized by
/// side-effecting hooks so dynamic custom mode injection, driver refresh, and
/// physical fallback can be exhaustively unit tested.
fn apply_auto_fit_display_resize<FResize, FInject, FRefresh>(
    target: &CompanionDisplay,
    aligned_w: u32,
    aligned_h: u32,
    req_fps: Option<u32>,
    mut resize_ephemeral: FResize,
    mut inject_custom: FInject,
    mut refresh_vdd: FRefresh,
) -> (&'static str, Option<(u32, u32, u32)>)
where
    FResize: FnMut(&str, u32, u32, Option<u32>) -> anyhow::Result<(u32, u32, u32)>,
    FInject: FnMut(u32, u32, Option<u32>) -> anyhow::Result<bool>,
    FRefresh: FnMut() -> anyhow::Result<bool>,
{
    if target.is_virtual {
        if let Ok(applied) = resize_ephemeral(&target.windows_name, aligned_w, aligned_h, req_fps) {
            return ("virtual-exact", Some(applied));
        }
        if needs_dynamic_custom_mode(target, aligned_w, aligned_h) {
            match inject_custom(aligned_w, aligned_h, req_fps) {
                Ok(true) => {
                    if let Err(err) = refresh_vdd() {
                        eprintln!(
                            "[auto-fit] refresh_vdd_display_modes failed after injecting {}x{}@{:?}: {err:#}",
                            aligned_w, aligned_h, req_fps
                        );
                    }
                }
                Ok(false) => {}
                Err(err) => {
                    eprintln!(
                        "[auto-fit] inject_vdd_dynamic_custom_mode({}x{}@{:?}) failed: {err:#}",
                        aligned_w, aligned_h, req_fps
                    );
                }
            }
            if let Ok(applied) =
                resize_ephemeral(&target.windows_name, aligned_w, aligned_h, req_fps)
            {
                return ("virtual-custom", Some(applied));
            }
        }
        let fallback = select_closest_display_mode(target, aligned_w, aligned_h)
            .unwrap_or((target.width, target.height, target.refresh_rate.max(60)));
        match resize_ephemeral(&target.windows_name, fallback.0, fallback.1, req_fps) {
            Ok(applied) => ("virtual-closest", Some(applied)),
            Err(err) => {
                eprintln!(
                    "[auto-fit] virtual fallback resize_ephemeral({} {}x{}@{:?}) failed: {err:#}",
                    target.windows_name, fallback.0, fallback.1, req_fps
                );
                ("virtual-failed", None)
            }
        }
    } else {
        match resize_ephemeral(&target.windows_name, aligned_w, aligned_h, None) {
            Ok(applied) => ("physical-exact", Some(applied)),
            Err(_) => {
                let fallback = select_closest_display_mode(target, aligned_w, aligned_h)
                    .unwrap_or((target.width, target.height, target.refresh_rate.max(60)));
                match resize_ephemeral(&target.windows_name, fallback.0, fallback.1, None) {
                    Ok(applied) => ("physical-closest", Some(applied)),
                    Err(_) => ("physical-failed", None),
                }
            }
        }
    }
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
        // Ticket #107: On physical monitors (especially mixed-resolution dual-monitor setups),
        // client window maximize/fullscreen must not silently snap the physical monitor to a
        // different resolution. Keep the physical display mode intact and let the client scale.
        return Ok(AutoFitOutcome {
            resize_kind: "physical-preserved",
            active_override: None,
            encoded_video: peer_fp.and_then(|fp| {
                crate::stream_admin::live_video_mode(host_fp, session_id, fp, None).ok()
            }),
            applied_dpi_percent: None,
        });
    }

    let (resize_kind, applied_mode) = apply_auto_fit_display_resize(
        target,
        aligned_w,
        aligned_h,
        req_fps,
        resize_display_mode_ephemeral,
        inject_vdd_dynamic_custom_mode,
        refresh_vdd_display_modes,
    );

    let applied_dpi_percent = client_dpi_percent.and_then(|pct| {
        let normalized = normalize_dpi_percent(pct);
        let target_dpi = get_display_scale(&target.windows_name)
            .map(|info| {
                if info.supported_percents.contains(&normalized) {
                    normalized
                } else {
                    info.supported_percents
                        .iter()
                        .copied()
                        .filter(|&p| p <= normalized)
                        .max()
                        .or_else(|| info.supported_percents.iter().copied().min())
                        .unwrap_or(normalized)
                }
            })
            .unwrap_or(normalized);
        match set_display_scale(&target.windows_name, target_dpi) {
            Ok(true) => Some(target_dpi),
            Ok(false) => None,
            Err(err) => {
                let msg = format!(
                    "AUTO_FIT_DPI_ERR session={session_id} target={} ({}) dpi={target_dpi}% (requested {normalized}%) err={err:#}",
                    target.device_id, target.windows_name
                );
                if let Some(r) = ctx.recovery.as_ref() {
                    r.append_diag_line(&msg);
                }
                eprintln!("[auto-fit] {msg}");
                None
            }
        }
    });

    let encoded_video = match (peer_fp, applied_mode) {
        (Some(fp), Some(mode)) => {
            let target_fps = req_fps.unwrap_or(mode.2.max(60));
            let desired = (mode.0 & !1, mode.1 & !1, target_fps);
            match crate::stream_admin::live_video_mode(
                host_fp,
                session_id,
                fp,
                Some(desired),
            ) {
                Ok(v) => Some(v),
                Err(err) => {
                    let msg = format!(
                        "AUTO_FIT_VIDEO_ERR session={session_id} target={} ({}) mode={}x{}@{} err={err:#}",
                        target.device_id, target.windows_name, desired.0, desired.1, desired.2
                    );
                    if let Some(r) = ctx.recovery.as_ref() {
                        r.append_diag_line(&msg);
                    }
                    eprintln!("[auto-fit] {msg}");
                    crate::stream_admin::live_video_mode(host_fp, session_id, fp, None).ok()
                }
            }
        }
        (Some(fp), None) => {
            crate::stream_admin::live_video_mode(host_fp, session_id, fp, None).ok()
        }
        _ => None,
    };

    Ok(AutoFitOutcome {
        resize_kind,
        active_override: applied_mode,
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

    #[test]
    fn dynamic_custom_mode_threshold_detects_non_standard_free_windows() {
        let mut disp = sample_display(vec![
            (1920, 1080, 60),
            (2560, 1440, 60),
            (2560, 1600, 60),
        ]);
        disp.is_virtual = true;

        // Exact preset needs no dynamic injection.
        assert!(!needs_dynamic_custom_mode(&disp, 1920, 1080));
        // Within 4% aspect and 8% dimensions of 1920x1080 -> no injection needed.
        assert!(!needs_dynamic_custom_mode(&disp, 1880, 1060));
        // Non-standard tall/square free window (1420x1180, aspect ~1.20) -> needs injection.
        assert!(needs_dynamic_custom_mode(&disp, 1420, 1180));
        // Non-standard ultra-narrow side-by-side window (1200x1360) -> needs injection.
        assert!(needs_dynamic_custom_mode(&disp, 1200, 1360));
    }

    #[test]
    fn virtual_display_injects_custom_mode_refreshes_and_switches_ephemeral() {
        let mut disp = sample_display(vec![(1920, 1080, 60), (2560, 1440, 60)]);
        disp.is_virtual = true;

        let mut injected = Vec::new();
        let mut refreshed = 0usize;
        let mut resize_calls = 0usize;

        let (kind, applied) = apply_auto_fit_display_resize(
            &disp,
            1420,
            1180,
            Some(90),
            |_name, w, h, fps| {
                resize_calls += 1;
                if resize_calls == 1 {
                    // First attempt fails because driver does not yet expose 1420x1180.
                    anyhow::bail!("mode not found")
                } else {
                    Ok((w, h, fps.unwrap_or(60)))
                }
            },
            |w, h, fps| {
                injected.push((w, h, fps));
                Ok(true)
            },
            || {
                refreshed += 1;
                Ok(true)
            },
        );

        assert_eq!(kind, "virtual-custom");
        assert_eq!(applied, Some((1420, 1180, 90)));
        assert_eq!(injected, vec![(1420, 1180, Some(90))]);
        assert_eq!(refreshed, 1);
        assert_eq!(resize_calls, 2);
    }

    #[test]
    fn failed_display_resize_returns_honest_failed_status_without_guessed_mode() {
        let disp = sample_display(vec![(1920, 1080, 60)]);
        let (kind, applied) = apply_auto_fit_display_resize(
            &disp,
            2560,
            1440,
            Some(120),
            |_name, _w, _h, _fps| anyhow::bail!("display switch rejected"),
            |_w, _h, _fps| Ok(false),
            || Ok(false),
        );
        assert_eq!(kind, "physical-failed");
        assert_eq!(applied, None);
    }

    #[test]
    fn physical_display_never_injects_vdd_and_falls_back_to_physical_closest() {
        let disp = sample_display(vec![
            (1920, 1080, 60),
            (2560, 1600, 60),
            (3440, 1440, 120),
        ]);
        let mut injected = false;
        let mut refreshed = false;

        let (kind, applied) = apply_auto_fit_display_resize(
            &disp,
            2480,
            1550,
            Some(60),
            |_name, w, h, _fps| {
                if (w, h) == (2560, 1600) {
                    Ok((2560, 1600, 60))
                } else {
                    anyhow::bail!("unsupported physical mode")
                }
            },
            |_w, _h, _fps| {
                injected = true;
                Ok(true)
            },
            || {
                refreshed = true;
                Ok(true)
            },
        );

        assert_eq!(kind, "physical-closest");
        assert_eq!(applied, Some((2560, 1600, 60)));
        assert!(!injected);
        assert!(!refreshed);
    }

    #[test]
    fn vdd_dynamic_custom_mode_injection_deduplicates_and_caps_pool() {
        use crate::virtual_devices::inject_vdd_dynamic_custom_mode_in_xml;

        let tmp = std::env::temp_dir().join(format!(
            "piulink_vdd_dynamic_pool_test_{}.xml",
            std::process::id()
        ));
        let seed_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<vdd_settings>
  <monitors><count>1</count></monitors>
  <global>
    <g_refresh_rate>60</g_refresh_rate>
  </global>
  <resolutions>
    <resolution>
      <width>1920</width>
      <height>1080</height>
      <refresh_rate>60</refresh_rate>
    </resolution>
  </resolutions>
</vdd_settings>
"#;
        std::fs::write(&tmp, seed_xml).unwrap();

        // Injecting an already-present curated mode is a no-op (deduplicated).
        assert!(!inject_vdd_dynamic_custom_mode_in_xml(&tmp, 1920, 1080, Some(60), 3).unwrap());

        // Inject 3 distinct custom modes (cap = 3).
        assert!(inject_vdd_dynamic_custom_mode_in_xml(&tmp, 1421, 1181, Some(60), 3).unwrap());
        // Duplicate of aligned 1420x1180@60 is deduplicated.
        assert!(!inject_vdd_dynamic_custom_mode_in_xml(&tmp, 1420, 1180, Some(60), 3).unwrap());
        assert!(inject_vdd_dynamic_custom_mode_in_xml(&tmp, 1500, 1100, Some(90), 3).unwrap());
        assert!(inject_vdd_dynamic_custom_mode_in_xml(&tmp, 1600, 1050, Some(120), 3).unwrap());

        // Injecting a 4th custom mode must evict the oldest (1420x1180) while keeping
        // the curated 1920x1080 preset intact.
        assert!(inject_vdd_dynamic_custom_mode_in_xml(&tmp, 1700, 1020, Some(60), 3).unwrap());

        let content = std::fs::read_to_string(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);

        assert!(content.contains("<width>1920</width>"));
        assert!(!content.contains("<width>1420</width>"));
        assert!(content.contains("<width>1500</width>"));
        assert!(content.contains("<width>1600</width>"));
        assert!(content.contains("<width>1700</width>"));
        assert!(content.contains("<g_refresh_rate>90</g_refresh_rate>"));
        assert!(content.contains("<g_refresh_rate>120</g_refresh_rate>"));
        assert_eq!(content.matches("<!-- piulink-dynamic-custom -->").count(), 3);
    }
}
