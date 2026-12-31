use super::context::CompanionContext;
use super::enumeration::{
    detect_preexisting_virtual_display, enumerate_displays, live_switch_capture_with_retry,
    live_switch_super_screen_with_retry,
};
use super::http::write_json_response;
use super::inventory::{build_inventory_with_context, capture_key_hex};
use super::types::*;
use crate::display_topology::{
    activate_exclusive_display,
    capture_desktop_mode, disable_display, disable_other_virtual_displays_after_exclusive_focus,
    ensure_physical_display_not_undersized, enter_super_screen_with_preexisting,
    finalize_physical_return, has_available_mttvdd_target, has_available_virtual_target,
    other_active_virtual_displays, prepare_physical_return, resize_display_mode,
    should_disable_other_virtual_display, should_teardown_virtual_on_super_screen_exit,
    snapshot_physical_recovery_if_missing_checked, PhysicalRecoverySnapshotOutcome,
    MANAGED_VIRTUAL_DISPLAY_ID,
};
use crate::virtual_devices::{create_vdd_output, inspect_vdd, set_vdd_enabled, set_vdd_monitor_count};
use serde::Deserialize;
use std::io::{BufReader, Read};
use std::time::Duration;

const ERR_DISPLAY_RECOVERY_SNAPSHOT_FAILED: &str = "display_recovery_snapshot_failed";

struct TopologyHoldGuard<F: FnOnce()> {
    release: Option<F>,
}

impl<F: FnOnce()> TopologyHoldGuard<F> {
    fn new(active: bool, release: F) -> Self {
        Self {
            release: active.then_some(release),
        }
    }

    fn is_active(&self) -> bool {
        self.release.is_some()
    }

    fn release_now(&mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

impl<F: FnOnce()> Drop for TopologyHoldGuard<F> {
    fn drop(&mut self) {
        self.release_now();
    }
}

fn acquire_topology_hold<'a>(
    host_fp: Option<&'a str>,
    session_id: &'a str,
    peer_fp: Option<&'a str>,
    hold_ms: u32,
) -> TopologyHoldGuard<impl FnOnce() + 'a> {
    let active = peer_fp.is_some_and(|fp| {
        crate::stream_admin::live_topology_hold(host_fp, session_id, fp, hold_ms).is_ok()
    });
    TopologyHoldGuard::new(active, move || {
        if let Some(fp) = peer_fp {
            let _ = crate::stream_admin::live_topology_hold(host_fp, session_id, fp, 0);
        }
    })
}

pub(super) fn handle_displays_session_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    content_length: usize,
    peer_fp: Option<&str>,
) -> std::io::Result<()> {
        if content_length < 2 || content_length > MAX_HTTP_BODY_BYTES {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }
        let mut buf = vec![0u8; content_length];
        reader.read_exact(&mut buf)?;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SessionDisplayCmd {
            session_id: String,
            action: String,
            #[serde(default)]
            key: Option<String>,
            #[serde(default)]
            expected_count: Option<i32>,
            #[serde(default)]
            width: Option<u32>,
            #[serde(default)]
            height: Option<u32>,
            #[serde(default)]
            fps: Option<u32>,
            #[serde(default)]
            client_dpi_percent: Option<u16>,
            #[serde(default)]
            fullscreen: Option<bool>,
        }
        let Ok(cmd) = serde_json::from_slice::<SessionDisplayCmd>(&buf) else {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        };
        if uuid::Uuid::parse_str(cmd.session_id.trim()).is_err() {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }

        let is_valid_hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        let valid_action_params = match cmd.action.as_str() {
            "list" | "extend-virtual" | "close-virtual-extension" => {
                cmd.key.is_none()
                    && cmd.expected_count.is_none()
                    && cmd.width.is_none()
                    && cmd.height.is_none()
                    && cmd.fps.is_none()
            }
            "capture" => {
                cmd.key.as_deref().is_some_and(|k| !k.trim().is_empty())
                    && cmd.expected_count.is_none()
                    && cmd.width.is_none()
                    && cmd.height.is_none()
                    && cmd.fps.is_none()
            }
            "enter-super-screen" | "exit-super-screen" => {
                let dims_ok = match (cmd.width, cmd.height) {
                    (None, None) => true,
                    (Some(w), Some(h)) => {
                        (320..=8192).contains(&w)
                            && (320..=8192).contains(&h)
                            && w % 2 == 0
                            && h % 2 == 0
                    }
                    _ => false,
                };
                let fps_ok = cmd.fps.is_none_or(|f| (15..=480).contains(&f));
                dims_ok && fps_ok && cmd.expected_count.is_none()
            }
            "stream-mode" => {
                cmd.key.as_deref().is_some_and(is_valid_hex64)
                    && cmd.width.is_some_and(|w| (320..=8192).contains(&w) && w % 2 == 0)
                    && cmd.height.is_some_and(|h| (320..=8192).contains(&h) && h % 2 == 0)
                    && cmd.fps.is_some_and(|f| (15..=480).contains(&f))
                    && cmd.expected_count.is_none()
            }
            "resize" | "resize-stream" | "resize-display-stream" => {
                cmd.key.as_deref().is_some_and(|k| !k.trim().is_empty())
                    && cmd.width.is_some_and(|w| w > 0)
                    && cmd.height.is_some_and(|h| h > 0)
                    && cmd.fps.is_none_or(|f| (15..=480).contains(&f))
                    && cmd.expected_count.is_none()
            }
            "auto-fit-stream" => {
                cmd.width.is_some_and(|w| (320..=8192).contains(&w))
                    && cmd.height.is_some_and(|h| (240..=8192).contains(&h))
                    && cmd.fps.is_none_or(|f| (15..=480).contains(&f))
                    && cmd
                        .client_dpi_percent
                        .is_none_or(|d| (50..=500).contains(&d))
                    && cmd.expected_count.is_none()
            }
            "enable" | "disable" => {
                cmd.key.as_deref().is_some_and(is_valid_hex64)
                    && cmd.expected_count.is_none()
                    && cmd.width.is_none()
                    && cmd.height.is_none()
                    && cmd.fps.is_none()
            }
            "create" => {
                cmd.key.is_none()
                    && cmd.expected_count.is_some_and(|c| (0..16).contains(&c))
                    && cmd.width.is_none()
                    && cmd.height.is_none()
                    && cmd.fps.is_none()
            }
            _ => false,
        };
        if !valid_action_params {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }

        let Ok(_gate_guard) = ctx.session_displays_lock.try_lock() else {
            return write_json_response(
                reader.into_inner(),
                409,
                &serde_json::json!({"error": "outputs_changed"}),
            );
        };

        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf) {
            *ctx.last_session_displays
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(val);
        }
        ctx.touch_session_display_lease(&cmd.session_id);

        let displays_now = ctx.current_displays();
        let selected_now = ctx
            .selected_display_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let display_key_for = |d: &CompanionDisplay| -> String {
            d.session_output_key
                .clone()
                .unwrap_or_else(|| capture_key_hex(&d.windows_name))
        };
        let target_by_key = cmd.key.as_deref().and_then(|k| {
            displays_now.iter().find(|d| {
                d.device_id.eq_ignore_ascii_case(k)
                    || d.windows_name.eq_ignore_ascii_case(k)
                    || display_key_for(d).eq_ignore_ascii_case(k)
                    || capture_key_hex(&d.windows_name).eq_ignore_ascii_case(k)
            })
        });
        let mut active_display = target_by_key
            .or_else(|| {
                selected_now.as_deref().and_then(|sel| {
                    displays_now.iter().find(|d| {
                        d.device_id.eq_ignore_ascii_case(sel)
                            || d.windows_name.eq_ignore_ascii_case(sel)
                    })
                })
            })
            .or_else(|| displays_now.iter().find(|d| d.is_selected))
            .or_else(|| displays_now.iter().find(|d| d.is_primary))
            .or_else(|| displays_now.first())
            .cloned();

        let super_screen_active = *ctx
            .exclusive_display
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            || ctx
                .recovery
                .as_ref()
                .and_then(|r| r.load_pending())
                .is_some_and(|e| e.super_screen_active);

        let started_at = std::time::Instant::now();
        let diag = |msg: &str| {
            if let Some(r) = ctx.recovery.as_ref() {
                r.append_diag_line(msg);
            }
            eprintln!("[display-session] {msg}");
        };
        let fmt_displays = |list: &[CompanionDisplay]| -> String {
            list.iter()
                .map(|d| {
                    format!(
                        "{}({}:{}:{}x{}@{})",
                        d.windows_name,
                        if d.is_virtual { "V" } else { "P" },
                        if d.is_primary { "pri" } else { "ext" },
                        d.width,
                        d.height,
                        d.refresh_rate
                    )
                })
                .collect::<Vec<_>>()
                .join(",")
        };
        if cmd.action != "list" {
            diag(&format!(
                "SESSION_REQ action={} session={} key={:?} mode={:?}x{:?}@{:?} super_active={} excl={} vext={} displays=[{}]",
                cmd.action,
                cmd.session_id,
                cmd.key,
                cmd.width,
                cmd.height,
                cmd.fps,
                super_screen_active,
                *ctx.exclusive_display.lock().unwrap_or_else(|e| e.into_inner()),
                *ctx.virtual_extension_active.lock().unwrap_or_else(|e| e.into_inner()),
                fmt_displays(&displays_now),
            ));
        }

        let mut encoded_video: Option<(u32, u32, u32)> = None;
        let mut active_override: Option<(u32, u32, u32)> = None;
        let mut auto_fit_kind: Option<&'static str> = None;
        let mut auto_fit_dpi: Option<u32> = None;
        let host_fp = Some(ctx.host_fingerprint.as_str());

        match cmd.action.as_str() {
            "list" => {
                if let Some(fp) = peer_fp {
                    encoded_video = crate::stream_admin::live_video_mode(
                        host_fp,
                        &cmd.session_id,
                        fp,
                        None,
                    )
                    .ok();
                }
            }
            "stream-mode" => {
                let (Some(w), Some(h), Some(f)) = (cmd.width, cmd.height, cmd.fps) else {
                    return write_json_response(
                        reader.into_inner(),
                        400,
                        &serde_json::json!({"error": "invalid_request"}),
                    );
                };
                if let Some(target) = active_display.as_ref() {
                    if let Some(applied) =
                        ensure_physical_display_not_undersized(target, w, h, Some(f))
                    {
                        active_override = Some(applied);
                    }
                }
                if let Some(fp) = peer_fp {
                    match crate::stream_admin::live_video_mode(
                        host_fp,
                        &cmd.session_id,
                        fp,
                        Some((w, h, f)),
                    ) {
                        Ok(v) => encoded_video = Some(v),
                        Err(_) => {
                            return write_json_response(
                                reader.into_inner(),
                                409,
                                &serde_json::json!({"error": "display_mode_unavailable"}),
                            );
                        }
                    }
                }
            }
            "auto-fit-stream" => {
                let (Some(w), Some(h)) = (cmd.width, cmd.height) else {
                    return write_json_response(
                        reader.into_inner(),
                        400,
                        &serde_json::json!({"error": "invalid_request"}),
                    );
                };
                let Some(target) = active_display.as_ref() else {
                    return write_json_response(
                        reader.into_inner(),
                        409,
                        &serde_json::json!({"error": "output_unavailable"}),
                    );
                };
                let mut hold_guard =
                    acquire_topology_hold(host_fp, &cmd.session_id, peer_fp, 7000);
                let auto_fit_res = super::auto_fit::handle_auto_fit_stream(
                    ctx,
                    &cmd.session_id,
                    peer_fp,
                    target,
                    w,
                    h,
                    cmd.fps,
                    cmd.client_dpi_percent,
                    cmd.fullscreen.unwrap_or(false),
                );
                hold_guard.release_now();
                match auto_fit_res {
                    Ok(outcome) => {
                        auto_fit_kind = Some(outcome.resize_kind);
                        active_override = outcome.active_override;
                        encoded_video = outcome.encoded_video;
                        auto_fit_dpi = outcome.applied_dpi_percent;
                    }
                    Err((err_code, status)) => {
                        return write_json_response(
                            reader.into_inner(),
                            status,
                            &serde_json::json!({"error": err_code}),
                        );
                    }
                }
            }
            "resize" | "resize-stream" | "resize-display-stream" => {
                let (Some(w), Some(h)) = (cmd.width, cmd.height) else {
                    return write_json_response(
                        reader.into_inner(),
                        400,
                        &serde_json::json!({"error": "invalid_request"}),
                    );
                };
                let Some(target) = active_display.as_ref() else {
                    return write_json_response(
                        reader.into_inner(),
                        409,
                        &serde_json::json!({"error": "output_unavailable"}),
                    );
                };
                let before = (target.width, target.height, target.refresh_rate);
                if !target.is_virtual {
                    let _ = snapshot_physical_recovery_if_missing_checked(ctx.recovery.as_ref());
                }
                let prev_video = peer_fp.and_then(|fp| {
                    crate::stream_admin::live_video_mode(host_fp, &cmd.session_id, fp, None)
                        .ok()
                });
                // When resizing a physical display during a live stream, keep the monitor's
                // current refresh rate instead of forcing the stream's encoded FPS onto it.
                let display_hz = if !target.is_virtual && cmd.action != "resize" {
                    None
                } else {
                    cmd.fps
                };
                let mut hold_guard = (cmd.action != "resize")
                    .then(|| acquire_topology_hold(host_fp, &cmd.session_id, peer_fp, 7000));
                let resize_attempt = resize_display_with_refresh_fallback(
                    &target.windows_name,
                    target.is_virtual,
                    w,
                    h,
                    display_hz,
                    before.2,
                    |hz| resize_display_mode(&target.windows_name, w, h, hz),
                    |inject_hz| {
                        let changed = crate::virtual_devices::inject_vdd_dynamic_custom_mode(
                            w,
                            h,
                            Some(inject_hz),
                        )?;
                        if changed {
                            let _ = crate::virtual_devices::refresh_vdd_display_modes();
                        }
                        Ok(changed)
                    },
                    || {
                        crate::virtual_devices::supported_refresh_rates_for_resolution(
                            &target.windows_name,
                            w,
                            h,
                        )
                    },
                );
                match resize_attempt {
                    Ok(applied) => {
                        if let Some(req_hz) = display_hz {
                            if applied.2 != req_hz {
                                diag(&format!(
                                    "RESIZE_HZ_FALLBACK session={} target={} ({}) requested={}x{}@{} applied={}x{}@{}",
                                    cmd.session_id,
                                    target.device_id,
                                    target.windows_name,
                                    w,
                                    h,
                                    req_hz,
                                    applied.0,
                                    applied.1,
                                    applied.2
                                ));
                            }
                        }
                        active_override = Some(applied);
                    }
                    Err(resize_err) => {
                        if let Some(g) = hold_guard.as_mut() {
                            g.release_now();
                        }
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({
                                "error": "display_mode_unavailable",
                                "message": format!("当前显示器不支持 {w}×{h} 分辨率（{resize_err}）"),
                            }),
                        );
                    }
                }
                if cmd.action != "resize" {
                    if let Some(fp) = peer_fp {
                        let applied_hz = active_override.map(|a| a.2).unwrap_or(before.2);
                        let target_fps = match (cmd.fps, display_hz) {
                            (Some(req_hz), Some(_)) if applied_hz > 0 && applied_hz < req_hz => {
                                applied_hz
                            }
                            (Some(req_hz), _) => req_hz,
                            (None, _) => applied_hz,
                        };
                        match crate::stream_admin::live_video_mode(
                            host_fp,
                            &cmd.session_id,
                            fp,
                            Some((w, h, target_fps)),
                        ) {
                            Ok(v) => {
                                diag(&format!(
                                    "RESIZE_VIDEO_OK session={} target={} ({}) requested={}x{}@{} encoded={v:?}",
                                    cmd.session_id, target.device_id, target.windows_name, w, h, target_fps
                                ));
                                encoded_video = Some(v);
                            }
                            Err(err) => {
                                diag(&format!(
                                    "RESIZE_VIDEO_ERR session={} target={} ({}) requested={}x{}@{} err={err:#}",
                                    cmd.session_id, target.device_id, target.windows_name, w, h, target_fps
                                ));
                                let mut rollback_failed = false;
                                if let Err(rb_err) = resize_display_mode(
                                    &target.windows_name,
                                    before.0,
                                    before.1,
                                    Some(before.2),
                                ) {
                                    rollback_failed = true;
                                    eprintln!(
                                        "[piulink-host] failed to roll back display '{}' to {}x{}@{}Hz: {rb_err:#}",
                                        target.windows_name, before.0, before.1, before.2
                                    );
                                    if let Some(recovery) = ctx.recovery.as_ref() {
                                        recovery.append_diag_line(&format!(
                                            "display_mode_rollback_failed target={} target_mode={}x{}@{}Hz err={rb_err}",
                                            target.windows_name, before.0, before.1, before.2
                                        ));
                                    }
                                }
                                if let Some(pv) = prev_video {
                                    let _ = crate::stream_admin::live_video_mode(
                                        host_fp,
                                        &cmd.session_id,
                                        fp,
                                        Some(pv),
                                    );
                                }
                                if let Some(g) = hold_guard.as_mut() {
                                    g.release_now();
                                }
                                let msg = if rollback_failed {
                                    format!("切换到 {w}×{h} 时视频编码器未能按时就绪，且原分辨率自动回滚失败（{err}）")
                                } else {
                                    format!("切换到 {w}×{h} 时视频编码器未能按时就绪，已恢复原分辨率（{err}）")
                                };
                                return write_json_response(
                                    reader.into_inner(),
                                    409,
                                    &serde_json::json!({
                                        "error": "display_mode_unavailable",
                                        "rollbackFailed": rollback_failed,
                                        "message": msg,
                                    }),
                                );
                            }
                        }
                    }
                }
                if let Some(g) = hold_guard.as_mut() {
                    g.release_now();
                }
            }
            "capture" => {
                if super_screen_active {
                    return write_json_response(
                        reader.into_inner(),
                        409,
                        &serde_json::json!({"error": "output_protected"}),
                    );
                }
                let Some(target) = target_by_key else {
                    return write_json_response(
                        reader.into_inner(),
                        409,
                        &serde_json::json!({"error": "output_unavailable"}),
                    );
                };
                if let Some(fp) = peer_fp {
                    let desired_mode =
                        resolve_capture_switch_encode_mode(target.width, target.height);
                    match crate::stream_admin::live_switch_capture(
                        host_fp,
                        &cmd.session_id,
                        fp,
                        &target.device_id,
                        desired_mode,
                    ) {
                        Ok(v) => {
                            *ctx.selected_display_id
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = Some(target.device_id.clone());
                            diag(&format!(
                                "CAPTURE_OK session={} target={} ({}) encoded={v:?}",
                                cmd.session_id, target.device_id, target.windows_name
                            ));
                            encoded_video = Some(v);
                        }
                        Err(err) => {
                            diag(&format!(
                                "CAPTURE_ERR session={} target={} ({}) err={err:#}",
                                cmd.session_id, target.device_id, target.windows_name
                            ));
                            if err.to_string().contains("failed with HTTP")
                                || crate::stream_admin::get_stream_state(host_fp).is_ok()
                            {
                                return write_json_response(
                                    reader.into_inner(),
                                    409,
                                    &serde_json::json!({
                                        "error": "outputs_changed",
                                        "detail": err.to_string(),
                                    }),
                                );
                            }
                        }
                    }
                } else {
                    *ctx.selected_display_id
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(target.device_id.clone());
                }
            }
            "extend-virtual" => {
                let _ = snapshot_physical_recovery_if_missing_checked(ctx.recovery.as_ref());
                let vdd = inspect_vdd(None);
                let _ = crate::virtual_devices::ensure_vdd_curated_settings();
                let via_admin = peer_fp.is_some_and(|fp| {
                    crate::stream_admin::virtual_display_enable(host_fp, &cmd.session_id, fp)
                        .is_ok()
                });
                if !via_admin {
                    if vdd.installed && !vdd.enabled {
                        if set_vdd_enabled(true).is_err() {
                            return write_json_response(
                                reader.into_inner(),
                                409,
                                &serde_json::json!({"error": "output_unavailable"}),
                            );
                        }
                    } else if !vdd.installed && !has_available_virtual_target() {
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({"error": "output_unavailable"}),
                        );
                    }
                }
                // Wait for Windows UMDF/PnP to finish initializing the newly enabled MttVDD
                // adapter BEFORE touching `MTTVirtualDisplayPipe`; sending `SETDISPLAYCOUNT`
                // mid-IddCxAdapterInitAsync crashes WUDFHost.exe (Event 10111).
                if !has_available_mttvdd_target() {
                    for _ in 0..30 {
                        std::thread::sleep(Duration::from_millis(50));
                        if has_available_mttvdd_target() {
                            break;
                        }
                    }
                }
                if !has_available_mttvdd_target() && inspect_vdd(None).enabled {
                    let desired_vdd = (ctx.active_virtual_lease_count().saturating_add(1)).clamp(1, 16) as u32;
                    let _ = set_vdd_monitor_count(desired_vdd);
                    for _ in 0..16 {
                        std::thread::sleep(Duration::from_millis(50));
                        if has_available_mttvdd_target() {
                            break;
                        }
                    }
                }
                ctx.upsert_session_display_lease(
                    &cmd.session_id,
                    peer_fp,
                    None,
                    Some(true),
                    None,
                );

                // Extending a virtual display MUST keep physical displays active and primary.
                // 1. If we entered from Super Screen / exclusive mode (or no physical display
                //    is currently active), wake/restore the physical displays while keeping
                //    the virtual display enabled, and keep the recovery journal intact (with
                //    `super_screen_active = false`) so disconnecting still restores the clean
                //    pre-session desktop and tears down MttVDD.
                // 2. Otherwise (normal desktop -> extend-virtual), explicitly attach MttVDD
                //    alongside the active physical display(s) so a previously saved Windows
                //    CCD virtual-only topology cannot turn off the physical primary monitor.
                let was_exclusive = *ctx
                    .exclusive_display
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let pending_before_extend =
                    ctx.recovery.as_ref().and_then(|r| r.load_pending());
                let preferred_primary_path = pending_before_extend
                    .as_ref()
                    .and_then(|p| p.primary_monitor_path.as_deref());
                let had_super_pending = pending_before_extend
                    .as_ref()
                    .is_some_and(|p| p.super_screen_active);
                let has_active_physical_now = ctx.current_displays().iter().any(|d| !d.is_virtual);
                diag(&format!(
                    "EXTEND_VIRTUAL_STATE session={} via_admin={via_admin} vdd_inst={} vdd_en={} has_mttvdd={} was_excl={was_exclusive} had_super_pending={had_super_pending} has_phys={has_active_physical_now} preferred_primary={preferred_primary_path:?}",
                    cmd.session_id,
                    vdd.installed,
                    inspect_vdd(None).enabled,
                    has_available_mttvdd_target(),
                ));
                if was_exclusive || had_super_pending || !has_active_physical_now {
                    let mut hold_guard =
                        acquire_topology_hold(host_fp, &cmd.session_id, peer_fp, 7000);
                    let hold_active = hold_guard.is_active();
                    let prep_res = prepare_physical_return(
                        None,
                        None,
                        None,
                        None,
                        ctx.recovery.as_ref(),
                    );
                    diag(&format!(
                        "EXTEND_VIRTUAL_PREP_PHYS session={} hold_active={hold_active} res={}",
                        cmd.session_id,
                        match &prep_res {
                            Ok(o) => format!("Ok(phys={} {}x{}@{} displays=[{}])", o.windows_name, o.width, o.height, o.fps, fmt_displays(&o.displays)),
                            Err(e) => format!("Err({e:#})"),
                        }
                    ));
                    ctx.upsert_session_display_lease(
                        &cmd.session_id,
                        peer_fp,
                        Some(false),
                        Some(true),
                        None,
                    );
                    if ctx.other_session_holds_exclusive(&cmd.session_id).is_none() {
                        *ctx.super_screen_virtual_preexisting
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = false;
                        if let Some(r) = ctx.recovery.as_ref() {
                            let _ = r.set_super_screen_active(false);
                        }
                    }
                    // Keep the stream alive on the virtual display instead of running
                    // `restore_primary_scales_and_windows_verified` mid-stream, which can
                    // churn DPI/window state while WGC is rebinding. Full scale/window
                    // restoration runs automatically on disconnect.
                    hold_guard.release_now();
                } else {
                    let attached = crate::display_topology::activate_virtual_display_keeping_physical_with_primary(
                        preferred_primary_path,
                    );
                    // Wait briefly for GDI/enumerate_displays() to observe the newly attached virtual display.
                    // Do NOT call `ChangeDisplaySettingsExW` here because it resets the dynamic CCD virtual path.
                    let mut after_list = enumerate_displays();
                    if attached && !after_list.iter().any(|d| d.is_virtual) {
                        for _ in 0..30 {
                            std::thread::sleep(Duration::from_millis(50));
                            after_list = enumerate_displays();
                            if after_list.iter().any(|d| d.is_virtual) {
                                break;
                            }
                        }
                    }
                    let has_virtual_after = after_list.iter().any(|d| d.is_virtual);
                    diag(&format!(
                        "EXTEND_VIRTUAL_ATTACH session={} attached={attached} has_virtual_after={has_virtual_after} displays_after=[{}]",
                        cmd.session_id,
                        fmt_displays(&after_list),
                    ));
                }
            }
            "close-virtual-extension" => {
                let pending_before_close =
                    ctx.recovery.as_ref().and_then(|r| r.load_pending());
                let currently_capturing_virtual =
                    active_display.as_ref().is_some_and(|d| d.is_virtual);
                let has_active_physical = displays_now.iter().any(|d| !d.is_virtual);
                let mut hold_guard =
                    acquire_topology_hold(host_fp, &cmd.session_id, peer_fp, 7000);
                let hold_active = hold_guard.is_active();

                // Zero-disconnect order when closing an extended virtual display:
                // 1. If capture is on the virtual display, pick an active physical display
                //    directly (only wake physical outputs if none are active).
                // 2. Live hot-switch capture onto the physical display FIRST.
                // 3. ONLY AFTER live_switch_capture succeeds, detach the virtual path from
                //    CCD without tearing down the PnP MttVDD driver mid-stream (avoiding a
                //    second DXGI reset / reconnect). Full PnP cleanup runs on disconnect.
                if currently_capturing_virtual || !has_active_physical {
                    let target_physical = if has_active_physical {
                        let preferred_primary_win = pending_before_close
                            .as_ref()
                            .and_then(|e| e.primary_monitor_path.as_deref())
                            .and_then(crate::display_topology::windows_name_for_monitor_path);
                        displays_now
                            .iter()
                            .find(|d| {
                                !d.is_virtual
                                    && preferred_primary_win.as_deref().is_some_and(|wn| {
                                        d.windows_name.eq_ignore_ascii_case(wn)
                                    })
                            })
                            .or_else(|| displays_now.iter().find(|d| !d.is_virtual && d.is_primary))
                            .or_else(|| displays_now.iter().find(|d| !d.is_virtual))
                            .cloned()
                            .map(|d| (d.device_id.clone(), d.windows_name.clone(), d.width, d.height, d.refresh_rate, displays_now.clone()))
                    } else {
                        None
                    };
                    let (target_id, target_win, target_w, target_h, target_fps, target_displays) =
                        if let Some(found) = target_physical {
                            found
                        } else {
                            match prepare_physical_return(
                                None,
                                None,
                                None,
                                None,
                                ctx.recovery.as_ref(),
                            ) {
                                Ok(o) => (
                                    o.active_display_id,
                                    o.windows_name,
                                    o.width,
                                    o.height,
                                    o.fps,
                                    o.displays,
                                ),
                                Err(err) => {
                                    hold_guard.release_now();
                                    return write_json_response(
                                        reader.into_inner(),
                                        409,
                                        &serde_json::json!({
                                            "error": "output_restore_pending",
                                            "detail": err.to_string(),
                                        }),
                                    );
                                }
                            }
                        };
                    if let Some(fp) = peer_fp {
                        let encode_mode = resolve_physical_switch_encode_mode(
                            target_w,
                            target_h,
                            cmd.fps,
                        );
                        match live_switch_capture_with_retry(
                            host_fp,
                            &cmd.session_id,
                            fp,
                            &target_id,
                            Some(encode_mode),
                        ) {
                            Ok(v) => encoded_video = Some(v),
                            Err(err) => {
                                hold_guard.release_now();
                                if err.to_string().contains("failed with HTTP")
                                    || crate::stream_admin::get_stream_state(host_fp).is_ok()
                                {
                                    return write_json_response(
                                        reader.into_inner(),
                                        409,
                                        &serde_json::json!({
                                            "error": "outputs_changed",
                                            "detail": err.to_string(),
                                        }),
                                    );
                                }
                            }
                        }
                    }
                    *ctx.selected_display_id
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(target_id.clone());
                    active_display = target_displays
                        .iter()
                        .find(|d| d.device_id == target_id || d.windows_name == target_win)
                        .cloned();
                    active_override = Some((target_w, target_h, target_fps));
                }

                let other_holds_virtual = ctx.other_session_holds_virtual(&cmd.session_id);
                ctx.release_session_display_lease(&cmd.session_id);
                let teardown_virtual = !other_holds_virtual
                    && should_teardown_virtual_on_super_screen_exit(
                        false,
                        pending_before_close.as_ref(),
                    );
                if !other_holds_virtual {
                    *ctx.super_screen_virtual_preexisting
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = false;
                    if let Some(r) = ctx.recovery.as_ref() {
                        let _ = r.set_super_screen_active(false);
                    }
                }
                if teardown_virtual {
                    // Detach virtual path from CCD only; keep MttVDD PnP adapter warm until
                    // the stream ends so there is no second DXGI topology reset / reconnect.
                    let _ = crate::display_topology::restore_available_physical_displays_with_primary(
                        pending_before_close
                            .as_ref()
                            .and_then(|e| e.primary_monitor_path.as_deref()),
                    );
                }
                hold_guard.release_now();
                if !hold_active && !other_holds_virtual {
                    finalize_physical_return(
                        host_fp,
                        false,
                        pending_before_close.as_ref(),
                        ctx.recovery.as_ref(),
                    );
                }
            }
            "enter-super-screen" => {
                if let Some(owner) = ctx.other_session_holds_exclusive(&cmd.session_id) {
                    diag(&format!(
                        "ENTER_SUPER_BUSY session={} owner={owner}",
                        cmd.session_id
                    ));
                    return write_json_response(
                        reader.into_inner(),
                        409,
                        &serde_json::json!({
                            "error": "exclusive_display_busy",
                            "detail": "another active session owns the exclusive display lease",
                        }),
                    );
                }
                let previous_baseline = ctx.recovery.as_ref().and_then(|r| r.load_pending());
                let prev_exclusive = *ctx
                    .exclusive_display
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let prev_selected = ctx
                    .selected_display_id
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let prev_virtual_preexisting = *ctx
                    .super_screen_virtual_preexisting
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let virtual_was_preexisting = detect_preexisting_virtual_display(
                    *ctx.virtual_extension_active
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()),
                    &ctx.current_displays(),
                    crate::stream_admin::virtual_display_status(host_fp)
                        .ok()
                        .is_some_and(|s| s.enabled),
                    inspect_vdd(None).enabled,
                );
                *ctx.super_screen_virtual_preexisting
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = virtual_was_preexisting;
                // Snapshot the clean physical desktop (primary monitor, DPI scales, modes,
                // windows) BEFORE enabling MttVDD so PnP arrival cannot pollute the baseline.
                if let Err(err) = crate::display_topology::snapshot_super_screen_recovery_if_missing(
                    ctx.recovery.as_ref(),
                    Some(virtual_was_preexisting),
                ) {
                    *ctx.super_screen_virtual_preexisting
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = prev_virtual_preexisting;
                    return write_json_response(
                        reader.into_inner(),
                        503,
                        &serde_json::json!({
                            "error": ERR_DISPLAY_RECOVERY_SNAPSHOT_FAILED,
                            "detail": err.to_string(),
                        }),
                    );
                }
                let mut hold_guard =
                    acquire_topology_hold(host_fp, &cmd.session_id, peer_fp, 7000);
                let hold_active = hold_guard.is_active();
                let rollback = || {
                    // Streaming continues after a failed switch. Consuming an existing
                    // journal here lets the next attempt snapshot a transient primary.
                    if let Some(entry) = previous_baseline.as_ref() {
                        if let Some(r) = ctx.recovery.as_ref() {
                            match r.acquire_lock() {
                                Ok(_journal_lock) => {
                                    let _ = crate::display_topology::restore_from_journal_entry(entry);
                                }
                                Err(err) => {
                                    r.append_diag_line(&format!(
                                        "ROLLBACK_LOCK_ERROR session={} error={err}",
                                        entry.session_id
                                    ));
                                }
                            }
                        } else {
                            let _ = crate::display_topology::restore_from_journal_entry(entry);
                        }
                    } else if let Some(r) = ctx.recovery.as_ref() {
                        let _ = r.repair_desktop();
                    } else {
                        let _ = crate::display_topology::restore_available_physical_displays();
                    }
                    *ctx.super_screen_virtual_preexisting.lock()
                        .unwrap_or_else(|e| e.into_inner()) = prev_virtual_preexisting;
                };
                // Prepare modes before either the admin or local path starts the driver.
                let _ = crate::virtual_devices::ensure_vdd_curated_settings();
                if let (Some(w), Some(h)) = (cmd.width, cmd.height) {
                    let _ = crate::virtual_devices::ensure_vdd_custom_mode(w, h, cmd.fps);
                }
                let admin_enabled = peer_fp.is_some_and(|fp| {
                    crate::stream_admin::virtual_display_enable(
                        host_fp,
                        &cmd.session_id,
                        fp,
                    )
                    .is_ok()
                });
                let mut vdd_enable_attempted_ok = admin_enabled;
                if !admin_enabled && !has_available_mttvdd_target() {
                    let vdd = inspect_vdd(None);
                    if vdd.installed && !vdd.enabled {
                        vdd_enable_attempted_ok = set_vdd_enabled(true).is_ok();
                    } else if vdd.enabled {
                        vdd_enable_attempted_ok = true;
                    }
                }
                // Wait for Windows UMDF/PnP to finish initializing the newly enabled MttVDD
                // adapter BEFORE touching `MTTVirtualDisplayPipe`; sending `SETDISPLAYCOUNT`
                // mid-IddCxAdapterInitAsync crashes WUDFHost.exe (Event 10111).
                if vdd_enable_attempted_ok && !has_available_mttvdd_target() {
                    for _ in 0..40 {
                        std::thread::sleep(Duration::from_millis(40));
                        if has_available_mttvdd_target() {
                            break;
                        }
                    }
                }
                if vdd_enable_attempted_ok && !has_available_mttvdd_target() && inspect_vdd(None).enabled {
                    let desired_vdd = (ctx.active_virtual_lease_count().saturating_add(1)).clamp(1, 16) as u32;
                    let _ = set_vdd_monitor_count(desired_vdd);
                    for _ in 0..20 {
                        std::thread::sleep(Duration::from_millis(40));
                        if has_available_mttvdd_target() {
                            break;
                        }
                    }
                }
                // When stream host supports `topology-hold`, it pauses old-output recovery while
                // we switch directly to exclusive MttVDD + target mode, so we only open WGC+NVENC
                // ONCE instead of 4-5 times. Fall back to 3-step extend-first for older stream hosts.
                let mut pre_switched_id: Option<String> = None;
                if !hold_active {
                    if has_available_mttvdd_target() {
                        let _ = crate::display_topology::activate_virtual_display_keeping_physical();
                    }
                    if let Some(fp) = peer_fp {
                        let pre_displays = enumerate_displays();
                        let pre_virt = pre_displays
                            .iter()
                            .find(|d| {
                                d.is_virtual && {
                                    let lower = d.name.to_ascii_lowercase();
                                    !lower.contains("gameviewer")
                                        && !lower.contains("mumu")
                                        && (lower.contains("piulink")
                                            || lower.contains("mttvdd")
                                            || lower.contains("mtt1337")
                                            || lower.contains("vdd by mtt")
                                            || lower.contains("virtual display"))
                                }
                            })
                            .or_else(|| {
                                pre_displays.iter().find(|d| {
                                    d.is_virtual
                                        && !d.name.to_ascii_lowercase().contains("gameviewer")
                                        && !d.name.to_ascii_lowercase().contains("mumu")
                                })
                            });
                        if let Some(pre_virt) = pre_virt {
                            let pre_mode = match (cmd.width, cmd.height) {
                                (Some(w), Some(h)) => Some((w, h, cmd.fps.unwrap_or(pre_virt.refresh_rate.max(60)))),
                                _ => None,
                            };
                            if let Ok(v) = live_switch_capture_with_retry(
                                host_fp,
                                &cmd.session_id,
                                fp,
                                &pre_virt.device_id,
                                pre_mode,
                            ) {
                                encoded_video = Some(v);
                                pre_switched_id = Some(pre_virt.device_id.clone());
                            }
                        }
                    }
                }
                match enter_super_screen_with_preexisting(
                    cmd.width,
                    cmd.height,
                    cmd.fps,
                    None,
                    ctx.recovery.as_ref(),
                    Some(virtual_was_preexisting),
                ) {
                    Ok(outcome) => {
                        ctx.upsert_session_display_lease(
                            &cmd.session_id,
                            peer_fp,
                            Some(true),
                            None,
                            Some(Some(outcome.active_display_id.clone())),
                        );
                        *ctx.selected_display_id
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) =
                            Some(outcome.active_display_id.clone());
                        active_display = outcome
                            .displays
                            .iter()
                            .find(|d| d.is_virtual && d.device_id == outcome.active_display_id)
                            .cloned();
                        active_override =
                            Some((outcome.width, outcome.height, outcome.fps));
                        if let Some(fp) = peer_fp {
                            let already_matched = pre_switched_id
                                .as_deref()
                                .is_some_and(|id| id.eq_ignore_ascii_case(&outcome.active_display_id))
                                && encoded_video
                                    .is_some_and(|(ew, eh, ef)| {
                                        ew == outcome.width
                                            && eh == outcome.height
                                            && (cmd.fps.is_none() || ef == outcome.fps)
                                    });
                            if !already_matched {
                                let switched = active_display.as_ref()
                                    .ok_or_else(|| anyhow::anyhow!("exclusive virtual display unavailable"))
                                    .and_then(|target| live_switch_super_screen_with_retry(
                                        host_fp,
                                        &cmd.session_id,
                                        fp,
                                        target,
                                        (outcome.width, outcome.height, outcome.fps),
                                    ));
                                match switched {
                                    Ok((video, confirmed)) => {
                                        *ctx.selected_display_id.lock().unwrap_or_else(|e| e.into_inner()) =
                                            Some(confirmed.device_id.clone());
                                        active_display = Some(confirmed);
                                        encoded_video = Some(video);
                                    }
                                    Err(err) => {
                                        hold_guard.release_now();
                                        rollback();
                                        ctx.upsert_session_display_lease(
                                            &cmd.session_id,
                                            peer_fp,
                                            Some(prev_exclusive),
                                            None,
                                            Some(prev_selected.clone()),
                                        );
                                        *ctx.selected_display_id
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner()) = prev_selected;
                                        let detail = err.to_string();
                                        let status = if detail.contains("failed with HTTP") {
                                            409
                                        } else {
                                            503
                                        };
                                        let code = if status == 409 {
                                            "outputs_changed"
                                        } else {
                                            "live_capture_switch_failed"
                                        };
                                        return write_json_response(
                                            reader.into_inner(),
                                            status,
                                            &serde_json::json!({
                                                "error": code,
                                                "detail": detail,
                                            }),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    Err(err) => {
                        hold_guard.release_now();
                        rollback();
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({
                                "error": "output_unavailable",
                                "detail": err.to_string(),
                            }),
                        );
                    }
                }
            }
            "exit-super-screen" => {
                if let Some(owner) = ctx.other_session_holds_exclusive(&cmd.session_id) {
                    diag(&format!(
                        "EXIT_SUPER_BUSY session={} owner={owner}",
                        cmd.session_id
                    ));
                    return write_json_response(
                        reader.into_inner(),
                        409,
                        &serde_json::json!({
                            "error": "exclusive_display_busy",
                            "detail": "another active session owns the exclusive display lease",
                        }),
                    );
                }
                let other_holds_virtual = ctx.other_session_holds_virtual(&cmd.session_id);
                let pending_before_exit = ctx.recovery.as_ref().and_then(|r| r.load_pending());
                let virtual_was_preexisting = *ctx
                    .super_screen_virtual_preexisting
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let teardown_virtual = !other_holds_virtual
                    && should_teardown_virtual_on_super_screen_exit(
                        virtual_was_preexisting,
                        pending_before_exit.as_ref(),
                    );
                let mut hold_guard =
                    acquire_topology_hold(host_fp, &cmd.session_id, peer_fp, 7000);
                let hold_active = hold_guard.is_active();
                // When `topology-hold` is active and we are tearing down the virtual display,
                // wake physical displays + detach virtual in ONE atomic SetDisplayConfig call
                // so capture rebuilds ONCE instead of twice.
                let detach_now = hold_active && teardown_virtual;
                match crate::display_topology::prepare_physical_return_ex(
                    cmd.key.as_deref(),
                    cmd.width,
                    cmd.height,
                    cmd.fps,
                    ctx.recovery.as_ref(),
                    detach_now,
                ) {
                    Ok(mut outcome) => {
                        if let (Some(w), Some(h)) = (cmd.width, cmd.height) {
                            if outcome.width < w || outcome.height < h {
                                if let Some(target) = outcome.displays.iter().find(|d| {
                                    d.device_id == outcome.active_display_id
                                        || d.windows_name == outcome.windows_name
                                }) {
                                    if let Some((nw, nh, nfps)) =
                                        ensure_physical_display_not_undersized(
                                            target, w, h, cmd.fps,
                                        )
                                    {
                                        outcome.width = nw;
                                        outcome.height = nh;
                                        outcome.fps = nfps;
                                    }
                                }
                            }
                        }
                        // 2. Live hot-switch capture onto the physical display FIRST
                        //    (with brief retry while DXGI enumerates newly woken outputs).
                        if let Some(fp) = peer_fp {
                            let encode_mode = resolve_physical_switch_encode_mode(
                                outcome.width,
                                outcome.height,
                                cmd.fps,
                            );
                            match live_switch_capture_with_retry(
                                host_fp,
                                &cmd.session_id,
                                fp,
                                &outcome.active_display_id,
                                Some(encode_mode),
                            ) {
                                Ok(v) => encoded_video = Some(v),
                                Err(err) => {
                                    hold_guard.release_now();
                                    if detach_now {
                                        if let Some(r) = ctx.recovery.as_ref() {
                                            r.append_diag_line(&format!(
                                                "EXIT_SUPER_LIVE_SWITCH_FAILED_AFTER_DETACH error={err}"
                                            ));
                                        }
                                        // Virtual display was already detached from CCD by prepare_physical_return_ex;
                                        // finalize physical desktop asynchronously without resetting preexisting unless cleared.
                                        if !other_holds_virtual {
                                            let bg_host_fp = ctx.host_fingerprint.clone();
                                            let bg_pending = pending_before_exit.clone();
                                            let bg_recovery = ctx.recovery.clone();
                                            let bg_session_lock = ctx.session_displays_lock.clone();
                                            let bg_preexisting = ctx.super_screen_virtual_preexisting.clone();
                                            std::thread::spawn(move || {
                                                let _bg_guard = bg_session_lock
                                                    .lock()
                                                    .unwrap_or_else(|e| e.into_inner());
                                                let vdd_cleared = finalize_physical_return(
                                                    Some(bg_host_fp.as_str()),
                                                    teardown_virtual,
                                                    bg_pending.as_ref(),
                                                    bg_recovery.as_ref(),
                                                );
                                                if vdd_cleared {
                                                    *bg_preexisting
                                                        .lock()
                                                        .unwrap_or_else(|e| e.into_inner()) = false;
                                                }
                                            });
                                        }
                                    }
                                    if err.to_string().contains("failed with HTTP")
                                        || crate::stream_admin::get_stream_state(host_fp).is_ok()
                                    {
                                        return write_json_response(
                                            reader.into_inner(),
                                            409,
                                            &serde_json::json!({
                                                "error": "outputs_changed",
                                                "detail": err.to_string(),
                                            }),
                                        );
                                    }
                                }
                            }
                        }
                        // 3. ONLY AFTER live_switch_capture succeeds, detach/disable virtual
                        //    display (unless preexisting or leased by another session) and restore saved primary/DPI scales.
                        ctx.release_session_display_lease(&cmd.session_id);
                        *ctx.selected_display_id
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) =
                            Some(outcome.active_display_id.clone());
                        active_display = outcome
                            .displays
                            .iter()
                            .find(|d| {
                                d.device_id == outcome.active_display_id
                                    || d.windows_name == outcome.windows_name
                            })
                            .cloned();
                        active_override =
                            Some((outcome.width, outcome.height, outcome.fps));
                        if teardown_virtual {
                            if !detach_now {
                                // Detach virtual path from CCD synchronously so the HTTP response
                                // immediately reflects physical-only displays, then disable the PnP
                                // virtual display driver and settle saved modes asynchronously.
                                let _ = crate::display_topology::restore_available_physical_displays_with_primary(
                                    pending_before_exit
                                        .as_ref()
                                        .and_then(|e| e.primary_monitor_path.as_deref()),
                                );
                            }
                        }
                        if !other_holds_virtual {
                            if let Some(r) = ctx.recovery.as_ref() {
                                if let Err(err) = r.set_super_screen_active(false) {
                                    r.append_diag_line(&format!(
                                        "EXIT_SUPER_CLEAR_FLAG_ERROR error={err}"
                                    ));
                                }
                            }
                        }
                        if !other_holds_virtual {
                            let bg_host_fp = ctx.host_fingerprint.clone();
                            let bg_exclusive = ctx.exclusive_display.clone();
                            let bg_pending = pending_before_exit.clone();
                            let bg_recovery = ctx.recovery.clone();
                            let bg_session_lock = ctx.session_displays_lock.clone();
                            let bg_preexisting = ctx.super_screen_virtual_preexisting.clone();
                            std::thread::spawn(move || {
                                let _bg_guard = bg_session_lock
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                let still_physical = !*bg_exclusive
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                if still_physical {
                                    if let Some(expected_entry) = bg_pending.as_ref() {
                                        let matches_current = bg_recovery.as_ref().is_none_or(|r| {
                                            r.load_pending()
                                                .is_some_and(|cur| cur.session_id == expected_entry.session_id)
                                        });
                                        if !matches_current {
                                            if let Some(r) = bg_recovery.as_ref() {
                                                r.append_diag_line(&format!(
                                                    "EXIT_SUPER_BG_SKIP_STALE session={}",
                                                    expected_entry.session_id
                                                ));
                                            }
                                            return;
                                        }
                                    }
                                    let vdd_cleared = finalize_physical_return(
                                        Some(bg_host_fp.as_str()),
                                        teardown_virtual,
                                        bg_pending.as_ref(),
                                        bg_recovery.as_ref(),
                                    );
                                    if vdd_cleared {
                                        *bg_preexisting
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner()) = false;
                                    }
                                }
                            });
                        }
                    }
                    Err(err) => {
                        hold_guard.release_now();
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({
                                "error": "output_restore_pending",
                                "detail": err.to_string(),
                            }),
                        );
                    }
                }
            }
            "enable" => {
                if let Some(owner) = ctx.other_session_holds_exclusive(&cmd.session_id) {
                    diag(&format!(
                        "ENABLE_EXCLUSIVE_BUSY session={} owner={owner}",
                        cmd.session_id
                    ));
                    return write_json_response(
                        reader.into_inner(),
                        409,
                        &serde_json::json!({
                            "error": "exclusive_display_busy",
                            "detail": "another active session owns the exclusive display lease",
                        }),
                    );
                }
                if super_screen_active {
                    return write_json_response(
                        reader.into_inner(),
                        409,
                        &serde_json::json!({"error": "output_protected"}),
                    );
                }
                let Some(target) = target_by_key else {
                    return write_json_response(
                        reader.into_inner(),
                        409,
                        &serde_json::json!({"error": "output_unavailable"}),
                    );
                };
                // Snapshot all active physical displays before turning off other physical
                // monitors so disconnecting the stream automatically restores them.
                let created_snapshot = match snapshot_physical_recovery_if_missing_checked(
                    ctx.recovery.as_ref(),
                ) {
                    PhysicalRecoverySnapshotOutcome::Created => true,
                    PhysicalRecoverySnapshotOutcome::Existing
                    | PhysicalRecoverySnapshotOutcome::NotApplicable => false,
                    PhysicalRecoverySnapshotOutcome::Failed(detail) => {
                        return write_json_response(
                            reader.into_inner(),
                            503,
                            &serde_json::json!({
                                "error": ERR_DISPLAY_RECOVERY_SNAPSHOT_FAILED,
                                "detail": detail,
                            }),
                        );
                    }
                };
                let was_virtual_extension_active = *ctx
                    .virtual_extension_active
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let activate_res = if let Some(activator) = &ctx.exclusive_display_activator {
                    activator(&target.windows_name, target.is_virtual)
                } else {
                    activate_exclusive_display(&target.windows_name, target.is_virtual)
                };
                match activate_res {
                    Ok(true) => {}
                    Ok(false) => {
                        if created_snapshot {
                            if let Some(r) = ctx.recovery.as_ref() {
                                let _ = r.clear();
                            }
                        }
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({
                                "error": "output_unavailable",
                                "detail": "failed to activate exclusive display",
                            }),
                        );
                    }
                    Err(err) => {
                        if created_snapshot && !ctx.other_session_holds_virtual(&cmd.session_id) {
                            if let Some(r) = ctx.recovery.as_ref() {
                                let _ = r.clear();
                            }
                        }
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({
                                "error": "output_unavailable",
                                "detail": err.to_string(),
                            }),
                        );
                    }
                }
                *ctx.selected_display_id
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(target.device_id.clone());
                ctx.upsert_session_display_lease(
                    &cmd.session_id,
                    peer_fp,
                    Some(true),
                    if !target.is_virtual { Some(false) } else { None },
                    Some(Some(target.device_id.clone())),
                );
                if !target.is_virtual && !ctx.other_session_holds_virtual(&cmd.session_id) {
                    let vdd_enabled = if ctx.display_enumerator.is_some() {
                        false
                    } else {
                        inspect_vdd(None).enabled
                    };
                    if should_disable_other_virtual_display(
                        target,
                        &displays_now,
                        was_virtual_extension_active,
                        vdd_enabled,
                    ) {
                        if let Some(vdd_disabler) = &ctx.virtual_display_disabler {
                            let _ = vdd_disabler();
                        } else if ctx.display_enumerator.is_none() {
                            disable_other_virtual_displays_after_exclusive_focus(host_fp, target);
                        }
                    }
                }
                let after_enable_displays = ctx.current_displays();
                for extra_virt in other_active_virtual_displays(&after_enable_displays, target) {
                    if let Some(disabler) = &ctx.display_disabler {
                        let _ = disabler(&extra_virt.windows_name);
                    } else if ctx.display_enumerator.is_none()
                        && !extra_virt.windows_name.trim().is_empty()
                    {
                        let _ = disable_display(&extra_virt.windows_name);
                    }
                }
                let _ = crate::display_topology::gather_windows_to_primary();
            }
            "disable" => {
                let Some(target) = target_by_key else {
                    return write_json_response(
                        reader.into_inner(),
                        409,
                        &serde_json::json!({"error": "output_unavailable"}),
                    );
                };
                if displays_now.len() <= 1 {
                    return write_json_response(
                        reader.into_inner(),
                        409,
                        &serde_json::json!({
                            "error": "output_protected",
                            "detail": "cannot disable the last remaining active display",
                        }),
                    );
                }
                let created_snapshot = if !target.is_virtual {
                    match snapshot_physical_recovery_if_missing_checked(ctx.recovery.as_ref()) {
                        PhysicalRecoverySnapshotOutcome::Created => true,
                        PhysicalRecoverySnapshotOutcome::Existing
                        | PhysicalRecoverySnapshotOutcome::NotApplicable => false,
                        PhysicalRecoverySnapshotOutcome::Failed(detail) => {
                            return write_json_response(
                                reader.into_inner(),
                                503,
                                &serde_json::json!({
                                    "error": ERR_DISPLAY_RECOVERY_SNAPSHOT_FAILED,
                                    "detail": detail,
                                }),
                            );
                        }
                    }
                } else {
                    false
                };
                if target.is_virtual && inspect_vdd(None).installed {
                    if let Err(err) = set_vdd_enabled(false) {
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({
                                "error": "output_unavailable",
                                "detail": err.to_string(),
                            }),
                        );
                    }
                } else {
                    let disable_res = if let Some(disabler) = &ctx.display_disabler {
                        disabler(&target.windows_name)
                    } else {
                        disable_display(&target.windows_name)
                    };
                    match disable_res {
                        Ok(true) => {}
                        Ok(false) => {
                            if created_snapshot {
                                if let Some(r) = ctx.recovery.as_ref() {
                                    let _ = r.clear();
                                }
                            }
                            return write_json_response(
                                reader.into_inner(),
                                409,
                                &serde_json::json!({
                                    "error": "output_unavailable",
                                    "detail": "failed to disable display",
                                }),
                            );
                        }
                        Err(err) => {
                            if created_snapshot {
                                if let Some(r) = ctx.recovery.as_ref() {
                                    let _ = r.clear();
                                }
                            }
                            let err_msg = err.to_string();
                            let err_code = if err_msg.contains("output_protected") {
                                "output_protected"
                            } else {
                                "output_unavailable"
                            };
                            return write_json_response(
                                reader.into_inner(),
                                409,
                                &serde_json::json!({
                                    "error": err_code,
                                    "detail": err_msg,
                                }),
                            );
                        }
                    }
                    let _ = crate::display_topology::gather_windows_to_primary();
                }
                let mut sel_guard = ctx
                    .selected_display_id
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if sel_guard.as_deref().is_some_and(|sel| {
                    sel.eq_ignore_ascii_case(&target.device_id)
                        || sel.eq_ignore_ascii_case(&target.windows_name)
                }) {
                    *sel_guard = None;
                }
            }
            "create" => {
                let vdd = inspect_vdd(None);
                if vdd.installed {
                    return write_json_response(
                        reader.into_inner(),
                        409,
                        &serde_json::json!({"error": "output_protected"}),
                    );
                }
                let expected = cmd.expected_count.unwrap_or(0) as u32;
                let res = if expected == 0 {
                    create_vdd_output().map(|_| ())
                } else {
                    set_vdd_monitor_count(expected + 1)
                };
                if res.is_err() {
                    return write_json_response(
                        reader.into_inner(),
                        409,
                        &serde_json::json!({"error": "creation_unconfirmed"}),
                    );
                }
            }
            _ => {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            }
        }

        let updated_displays = ctx.current_displays();
        let inv = build_inventory_with_context(ctx, None);
        let capture_disp = active_display
            .as_ref()
            .and_then(|ad| {
                updated_displays
                    .iter()
                    .find(|d| d.device_id == ad.device_id || d.windows_name == ad.windows_name)
            })
            .or_else(|| updated_displays.iter().find(|d| d.is_selected))
            .or_else(|| updated_displays.iter().find(|d| d.is_primary))
            .or_else(|| updated_displays.first());

        let capture_key = capture_disp.map(display_key_for);
        let outputs: Vec<serde_json::Value> = updated_displays
            .iter()
            .map(|d| {
                let k = display_key_for(d);
                let is_cap = capture_key.as_deref() == Some(k.as_str());
                serde_json::json!({
                    "key": k,
                    "name": d.name,
                    "active": true,
                    "virtual": d.is_virtual,
                    "capture": is_cap,
                })
            })
            .collect();

        let capture_desktop = capture_disp.map(|d| {
            let (cw, ch, cf, modes) = match capture_desktop_mode(&d.windows_name) {
                Ok(snap) => {
                    let (w, h, f) = active_override.unwrap_or((snap.width, snap.height, snap.fps));
                    let ms: Vec<CompanionDisplayMode> = snap
                        .modes
                        .into_iter()
                        .map(|(mw, mh, mf)| CompanionDisplayMode {
                            width: mw,
                            height: mh,
                            fps: mf,
                        })
                        .collect();
                    (w, h, f, ms)
                }
                Err(_) => {
                    let (w, h, f) =
                        active_override.unwrap_or((d.width, d.height, d.refresh_rate));
                    (w, h, f, d.modes.clone())
                }
            };
            serde_json::json!({
                "key": display_key_for(d),
                "current": { "width": cw, "height": ch, "fps": cf },
                "modes": modes,
            })
        });
        let virtual_desktop = capture_disp
            .filter(|d| d.is_virtual)
            .and(capture_desktop.clone());
        let auto_fit_failed = matches!(auto_fit_kind, Some("virtual-failed" | "physical-failed"));
        let encoded_json = if auto_fit_kind.is_some() {
            // For auto-fit-stream, only report confirmed encoder video mode; never fabricate
            // a guessed fallback resolution when display switch or encoder resize failed.
            encoded_video
        } else {
            encoded_video.or_else(|| {
                capture_disp.map(|d| active_override.unwrap_or((d.width, d.height, d.refresh_rate)))
            })
        }
        .map(|(w, h, f)| serde_json::json!({ "width": w, "height": h, "fps": f }));
        let response_status = if auto_fit_failed {
            "failed"
        } else {
            "accepted"
        };

        let vdd_managed = inv.managed_virtual_display.is_some();
        let super_screen_now = *ctx
            .exclusive_display
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            || ctx
                .recovery
                .as_ref()
                .and_then(|r| r.load_pending())
                .is_some_and(|e| e.super_screen_active);
        let (virtual_ext_active, virtual_ext_capture) = compute_virtual_extension_flags(
            super_screen_now,
            *ctx.virtual_extension_active
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
            updated_displays.iter().any(|d| d.is_virtual),
            capture_disp.is_some_and(|d| d.is_virtual),
        );

        let mut resp = serde_json::json!({
            "status": response_status,
            "superScreenActive": super_screen_now,
            "outputs": outputs,
            "virtualCount": if vdd_managed { serde_json::Value::Null } else { serde_json::json!(updated_displays.iter().filter(|d| d.is_virtual).count()) },
            "createStatus": if vdd_managed { "managed" } else { "ready" },
            "virtualDesktop": virtual_desktop,
            "captureDesktop": capture_desktop,
            "encodedVideo": encoded_json,
            "displays": inv.displays,
            "virtualResolutions": inv.virtual_resolutions,
            "virtualRefreshRates": inv.virtual_refresh_rates,
        });
        if let Some(obj) = resp.as_object_mut() {
            if let Some(kind) = auto_fit_kind {
                obj.insert("resizeKind".to_string(), serde_json::json!(kind));
            }
            if let Some(dpi) = auto_fit_dpi {
                obj.insert("appliedDpiPercent".to_string(), serde_json::json!(dpi));
            }
        }
        if vdd_managed {
            if let Some(obj) = resp.as_object_mut() {
                obj.insert(
                    "virtualExtension".to_string(),
                    serde_json::json!({
                        "available": true,
                        "active": virtual_ext_active,
                        "capture": virtual_ext_capture,
                        "deviceId": MANAGED_VIRTUAL_DISPLAY_ID,
                    }),
                );
            }
        }
        if cmd.action != "list" {
            diag(&format!(
                "SESSION_RESP action={} session={} elapsed_ms={} superScreenActive={} vext_active={} vext_capture={} capture={:?} displays=[{}]",
                cmd.action,
                cmd.session_id,
                started_at.elapsed().as_millis(),
                super_screen_now,
                virtual_ext_active,
                virtual_ext_capture,
                capture_disp.map(|d| format!("{}({})", d.windows_name, if d.is_virtual { "V" } else { "P" })),
                fmt_displays(&updated_displays),
            ));
        }
        write_json_response(reader.into_inner(), 200, &resp)
}

pub(super) fn compute_virtual_extension_flags(
    super_screen_now: bool,
    extension_flag: bool,
    has_virtual_display: bool,
    capturing_virtual: bool,
) -> (bool, bool) {
    if super_screen_now {
        (false, false)
    } else {
        (
            extension_flag || has_virtual_display,
            capturing_virtual,
        )
    }
}

/// Resolves the `(width, height, fps)` mode passed to `live_switch_capture` when switching
/// back to a physical display.
///
/// - Aligns odd dimensions down to even values so encoder validation never rejects them.
/// - Preserves the session's already-negotiated stream fps (`0`) unless the client explicitly
///   requested a target `fps`, preventing high-refresh physical monitors (e.g. 200Hz) from
///   forcing the encoder fps above the client's negotiated budget and causing corruption.
pub(crate) fn resolve_physical_switch_encode_mode(
    width: u32,
    height: u32,
    requested_fps: Option<u32>,
) -> (u32, u32, u32) {
    let even_w = if width > 1 { width & !1 } else { width };
    let even_h = if height > 1 { height & !1 } else { height };
    let fps = requested_fps.filter(|&f| (15..=480).contains(&f)).unwrap_or(0);
    (even_w, even_h, fps)
}

/// Resolves the optional `(width, height, fps)` encode mode when switching capture to a
/// specific display via `action=capture`. Matches the target display's active resolution
/// (aligned to even dimensions, preserving session fps via `0`) so switching from a
/// higher-resolution super-screen (e.g. 4K) to a 2K physical display does not keep
/// upscaling to the old resolution.
/// Attempts to resize `windows_name` to `(w, h)` at `display_hz`.
/// If the initial attempt fails:
/// 1. For virtual displays, injects `(w, h, inject_hz)` into `vdd_settings.xml` and refreshes modes.
/// 2. If `display_hz` was specified and still fails (e.g. `DISP_CHANGE_BADMODE (-2)` because the
///    resolution only supports lower refresh rates like 60Hz instead of 144Hz), automatically
///    retries with supported refresh rates for `(w, h)` (highest `<= requested` first, then any
///    supported rate, then `None` to let Windows pick the default refresh rate).
#[allow(clippy::too_many_arguments)]
fn resize_display_with_refresh_fallback<FResize, FInject, FSupportedHz>(
    _windows_name: &str,
    is_virtual: bool,
    _w: u32,
    _h: u32,
    display_hz: Option<u32>,
    before_hz: u32,
    mut try_resize: FResize,
    mut inject_vdd: FInject,
    mut supported_hz_for_res: FSupportedHz,
) -> anyhow::Result<(u32, u32, u32)>
where
    FResize: FnMut(Option<u32>) -> anyhow::Result<(u32, u32, u32)>,
    FInject: FnMut(u32) -> anyhow::Result<bool>,
    FSupportedHz: FnMut() -> Vec<u32>,
{
    let initial_err = match try_resize(display_hz) {
        Ok(applied) => return Ok(applied),
        Err(err) => err,
    };

    let mut last_err = initial_err;
    if is_virtual {
        let inject_hz = display_hz.unwrap_or(before_hz.max(60));
        if matches!(inject_vdd(inject_hz), Ok(true)) {
            match try_resize(display_hz) {
                Ok(applied) => return Ok(applied),
                Err(err) => last_err = err,
            }
        }
    }

    if let Some(requested_hz) = display_hz {
        let mut supported = supported_hz_for_res();
        supported.sort_unstable_by(|a, b| b.cmp(a));
        supported.dedup();

        // Prefer the highest supported refresh rate <= requested_hz, then any other supported rate.
        let mut fallback_order: Vec<u32> = supported
            .iter()
            .copied()
            .filter(|&hz| hz != requested_hz && hz < requested_hz)
            .collect();
        for hz in supported {
            if hz != requested_hz && !fallback_order.contains(&hz) {
                fallback_order.push(hz);
            }
        }

        for hz in fallback_order {
            if let Ok(applied) = try_resize(Some(hz)) {
                return Ok(applied);
            }
        }
        if let Ok(applied) = try_resize(None) {
            return Ok(applied);
        }
    }

    Err(last_err)
}

pub(crate) fn resolve_capture_switch_encode_mode(
    width: u32,
    height: u32,
) -> Option<(u32, u32, u32)> {
    let (even_w, even_h, fps) = resolve_physical_switch_encode_mode(width, height, None);
    ((320..=8192).contains(&even_w) && (240..=8192).contains(&even_h)).then_some((even_w, even_h, fps))
}

#[cfg(test)]
mod virtual_extension_state_tests {
    use super::{
        compute_virtual_extension_flags, resize_display_with_refresh_fallback,
        resolve_capture_switch_encode_mode, resolve_physical_switch_encode_mode, TopologyHoldGuard,
    };

    #[test]
    fn topology_hold_guard_releases_once_on_drop_or_explicit_release() {
        let releases = std::cell::Cell::new(0usize);
        {
            let _guard = TopologyHoldGuard::new(true, || releases.set(releases.get() + 1));
            // Simulate early return on error path.
        }
        assert_eq!(releases.get(), 1);

        let releases = std::cell::Cell::new(0usize);
        {
            let mut guard = TopologyHoldGuard::new(true, || releases.set(releases.get() + 1));
            assert!(guard.is_active());
            guard.release_now();
            assert!(!guard.is_active());
            assert_eq!(releases.get(), 1);
            // Subsequent drop must not double-release.
        }
        assert_eq!(releases.get(), 1);

        let releases = std::cell::Cell::new(0usize);
        {
            let guard = TopologyHoldGuard::new(false, || releases.set(releases.get() + 1));
            assert!(!guard.is_active());
        }
        assert_eq!(releases.get(), 0);
    }

    #[test]
    fn super_screen_excludes_virtual_extension_flags() {
        assert_eq!(
            compute_virtual_extension_flags(true, false, true, true),
            (false, false)
        );
        assert_eq!(
            compute_virtual_extension_flags(true, true, true, true),
            (false, false)
        );
    }

    #[test]
    fn extended_virtual_reports_active_and_capture_accurately() {
        assert_eq!(
            compute_virtual_extension_flags(false, true, true, false),
            (true, false)
        );
        assert_eq!(
            compute_virtual_extension_flags(false, true, true, true),
            (true, true)
        );
        assert_eq!(
            compute_virtual_extension_flags(false, false, false, false),
            (false, false)
        );
    }

    #[test]
    fn physical_switch_preserves_session_fps_unless_requested_and_aligns_odd_dims() {
        assert_eq!(
            resolve_physical_switch_encode_mode(2560, 1440, None),
            (2560, 1440, 0)
        );
        assert_eq!(
            resolve_physical_switch_encode_mode(2561, 1441, Some(120)),
            (2560, 1440, 120)
        );
        assert_eq!(
            resolve_physical_switch_encode_mode(1920, 1080, Some(480)),
            (1920, 1080, 480)
        );
        assert_eq!(
            resolve_physical_switch_encode_mode(1920, 1080, Some(0)),
            (1920, 1080, 0)
        );
        assert_eq!(
            resolve_capture_switch_encode_mode(2560, 1440),
            Some((2560, 1440, 0))
        );
        assert_eq!(
            resolve_capture_switch_encode_mode(2561, 1441),
            Some((2560, 1440, 0))
        );
        assert_eq!(resolve_capture_switch_encode_mode(0, 0), None);
    }

    #[test]
    fn resize_display_with_refresh_fallback_downgrades_from_unsupported_144hz_to_60hz() {
        let mut attempted: Vec<Option<u32>> = Vec::new();
        let applied = resize_display_with_refresh_fallback(
            r"\\.\DISPLAY2",
            true,
            2560,
            1600,
            Some(144),
            60,
            |hz| {
                attempted.push(hz);
                if hz == Some(60) {
                    Ok((2560, 1600, 60))
                } else {
                    anyhow::bail!("DISP_CHANGE_BADMODE (-2)")
                }
            },
            |_inject_hz| Ok(false),
            || vec![60],
        )
        .expect("should succeed by falling back to supported 60Hz");
        assert_eq!(applied, (2560, 1600, 60));
        assert_eq!(attempted, vec![Some(144), Some(60)]);
    }

    #[test]
    fn resize_display_with_refresh_fallback_tries_highest_below_requested_then_none() {
        let mut attempted: Vec<Option<u32>> = Vec::new();
        let applied = resize_display_with_refresh_fallback(
            r"\\.\DISPLAY1",
            false,
            2560,
            1600,
            Some(144),
            60,
            |hz| {
                attempted.push(hz);
                if hz.is_none() {
                    Ok((2560, 1600, 60))
                } else {
                    anyhow::bail!("DISP_CHANGE_BADMODE (-2)")
                }
            },
            |_| panic!("must not inject VDD mode on physical display"),
            || vec![60, 120, 165],
        )
        .expect("should fall back to None when explicit Hz probes fail");
        assert_eq!(applied, (2560, 1600, 60));
        assert_eq!(
            attempted,
            vec![Some(144), Some(120), Some(60), Some(165), None]
        );
    }
}
