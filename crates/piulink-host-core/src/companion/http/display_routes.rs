use super::{extract_upstream_http_status, write_json_response};
use crate::companion::context::CompanionContext;
use crate::companion::inventory::utc_rfc3339_plus_secs;
use crate::companion::types::{ActiveDisplayLease, DISPLAY_LEASE_TTL};
use crate::display_topology::{
    apply_display_selection, ensure_physical_display_not_undersized,
    has_available_mttvdd_target, has_known_physical_display, validate_selection_request,
    DisplaySelectionRequest, MANAGED_VIRTUAL_DISPLAY_ID,
};
use serde::Deserialize;
use std::io::{BufReader, Read, Write};
use std::net::IpAddr;
use std::time::{Duration, Instant};

const STREAM_ADMIN_AUTH_FAILED_MESSAGE: &str =
    "Host 本地管理凭据不同步，请重启 PiuLink Host 服务 (Host local stream admin credentials out of sync; restart PiuLink Host service).";

#[derive(Debug, Clone, PartialEq, Eq)]
struct StreamAdminErrorMapping {
    status: u16,
    code: &'static str,
    upstream: Option<u16>,
    message: Option<&'static str>,
}

fn classify_stream_admin_error(detail: &str, default_code: &'static str) -> StreamAdminErrorMapping {
    let upstream = extract_upstream_http_status(detail);
    match upstream {
        Some(401) => StreamAdminErrorMapping {
            status: 502,
            code: "stream_admin_auth_failed",
            upstream,
            message: Some(STREAM_ADMIN_AUTH_FAILED_MESSAGE),
        },
        Some(409) => StreamAdminErrorMapping {
            status: 409,
            code: "stream_active",
            upstream,
            message: None,
        },
        _ => StreamAdminErrorMapping {
            status: 503,
            code: default_code,
            upstream,
            message: None,
        },
    }
}

fn build_stream_admin_error_body(
    mapped: &StreamAdminErrorMapping,
    detail: &str,
) -> serde_json::Value {
    let mut body = serde_json::json!({
        "error": mapped.code,
        "detail": detail,
        "upstreamStatus": mapped.upstream,
    });
    if let Some(message) = mapped.message {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("message".to_string(), serde_json::json!(message));
        }
    }
    body
}

pub(super) fn handle_displays_select_route<S: Read + Write>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    content_length: usize,
    peer_ip: IpAddr,
    peer_fp: Option<&str>,
) -> std::io::Result<()> {
    if content_length < 2 || content_length > 4096 {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_request"}),
        );
    }
    let mut buf = vec![0u8; content_length];
    reader.read_exact(&mut buf)?;
    let Ok(mut req) = serde_json::from_slice::<DisplaySelectionRequest>(&buf) else {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_json"}),
        );
    };
    if let Err(err) = validate_selection_request(&req) {
        let msg = err.to_string();
        let code = if msg.contains("scale") {
            "invalid_display_scale"
        } else if msg.contains("dimensions") || msg.contains("width and height") {
            "invalid_resolution"
        } else {
            "invalid_request"
        };
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": code, "detail": msg}),
        );
    }
    let exclusive = req.exclusive_display.unwrap_or(false);
    let device_id_trimmed = req
        .display_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if req.gather_windows.unwrap_or(false) && (exclusive || device_id_trimmed.is_none()) {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_window_target"}),
        );
    }
    if !exclusive
        && device_id_trimmed
            .is_some_and(|id| id.eq_ignore_ascii_case(MANAGED_VIRTUAL_DISPLAY_ID))
        && has_known_physical_display()
    {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_display"}),
        );
    }
    if exclusive && device_id_trimmed.is_none() {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "exclusive_requires_display"}),
        );
    }
    if req.scale_percent.is_some() && device_id_trimmed.is_none() {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_display_scale"}),
        );
    }
    if !exclusive && req.width.is_some() {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_resolution"}),
        );
    }

    let request_id = req
        .request_id
        .as_deref()
        .and_then(|s| uuid::Uuid::parse_str(s).ok())
        .map(|u| u.to_string())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    req.request_id = Some(request_id.clone());

    let mode_str = match (req.width, req.height) {
        (Some(w), Some(h)) => Some(format!("{w}x{h}x{}", req.refresh_rate.unwrap_or(60))),
        _ => None,
    };

    // Serialize the entire display selection + topology preparation / snapshot / VDD enable
    // transaction against `RecoveryWatcher::repair_desktop()` and `/v1/displays/session`.
    let _session_guard = ctx.lock_session_displays();

    let host_fp = Some(ctx.host_fingerprint.as_str());
    if let Some(fp) = peer_fp {
        let wants_managed_vdd = req.enable_virtual_display.unwrap_or(false)
            || req
                .display_id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(MANAGED_VIRTUAL_DISPLAY_ID));
        let allow_shared = !req.exclusive_display.unwrap_or(false) && !wants_managed_vdd;
        if let Err(err) = ctx.arm_stream_launch(&request_id, fp, peer_ip) {
            let detail = err.to_string();
            let mapped = classify_stream_admin_error(&detail, "stream_launch_arm_failed");
            if let Some(r) = ctx.recovery.as_ref() {
                r.append_diag_line(&format!(
                    "PREPARE_ERR status={} code={} detail={detail}",
                    mapped.status, mapped.code
                ));
            }
            return write_json_response(
                reader.into_inner(),
                mapped.status,
                &build_stream_admin_error_body(&mapped, &detail),
            );
        }
        let joined_shared = match ctx.prepare_display_lease_shared(
            &request_id,
            fp,
            false,
            None,
            mode_str.as_deref(),
            allow_shared,
        ) {
            Ok(joined) => joined,
            Err(err) => {
                let _ = crate::stream_admin::abort_stream_prepared(
                    host_fp,
                    &request_id,
                    fp,
                );
                let detail = err.to_string();
                let mapped =
                    classify_stream_admin_error(&detail, "display_lease_prepare_failed");
                let mut body = build_stream_admin_error_body(&mapped, &detail);
                if mapped.status == 409 {
                    if let Some(obj) = body.as_object_mut() {
                        obj.insert("retrySamePermit".to_string(), serde_json::json!(true));
                    }
                }
                return write_json_response(reader.into_inner(), mapped.status, &body);
            }
        };
        if joined_shared {
            if let Err(err) = ctx.prepare_display_lease_shared(
                &request_id,
                fp,
                true,
                None,
                mode_str.as_deref(),
                true,
            ) {
                let _ = crate::stream_admin::abort_stream_prepared(
                    host_fp,
                    &request_id,
                    fp,
                );
                let detail = err.to_string();
                let mapped =
                    classify_stream_admin_error(&detail, "display_lease_prepare_failed");
                return write_json_response(
                    reader.into_inner(),
                    mapped.status,
                    &build_stream_admin_error_body(&mapped, &detail),
                );
            }
            let selected_display_id = ctx
                .selected_display_id
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .unwrap_or_default();
            let body = serde_json::json!({
                "status": "ready",
                "requestId": request_id,
                "expiresAt": utc_rfc3339_plus_secs(45),
                "selectedDisplayId": selected_display_id,
                "joinedShared": true,
            });
            return write_json_response(reader.into_inner(), 200, &body);
        }
        if wants_managed_vdd {
            // Snapshot clean physical display topology (primary monitor, DPI scales,
            // modes, windows) BEFORE enabling MttVDD so PnP arrival cannot pollute
            // the recovery baseline recorded by `apply_display_selection`.
            // Only mark `super_screen_active = true` when the request explicitly
            // asks for exclusive Super Screen; non-exclusive virtual display
            // requests (extended virtual display) must keep `super_screen_active = false`.
            let is_exclusive_request = req.exclusive_display == Some(true);
            let snap_res = if is_exclusive_request {
                crate::display_topology::snapshot_super_screen_recovery_if_missing(
                    ctx.recovery.as_ref(),
                    Some(false),
                )
            } else {
                match crate::display_topology::snapshot_physical_recovery_if_missing_checked(
                    ctx.recovery.as_ref(),
                ) {
                    crate::display_topology::PhysicalRecoverySnapshotOutcome::Failed(msg) => {
                        Err(anyhow::anyhow!(msg))
                    }
                    _ => Ok(()),
                }
            };
            if let Err(err) = snap_res {
                let _ = crate::stream_admin::abort_stream_prepared(host_fp, &request_id, fp);
                return write_json_response(
                    reader.into_inner(),
                    503,
                    &serde_json::json!({
                        "error": "display_recovery_snapshot_failed",
                        "detail": err.to_string()
                    }),
                );
            }
            // MttVDD reads the mode table during PnP arrival, so write any custom mode first.
            let _ = crate::virtual_devices::ensure_vdd_curated_settings();
            if let (Some(w), Some(h)) = (req.width, req.height) {
                let _ = crate::virtual_devices::ensure_vdd_custom_mode(w, h, req.refresh_rate);
            }
            if let Err(err) = crate::stream_admin::virtual_display_enable(host_fp, &request_id, fp) {
                if !has_available_mttvdd_target() {
                    let _ = crate::stream_admin::abort_stream_prepared(
                        host_fp,
                        &request_id,
                        fp,
                    );
                    return write_json_response(
                        reader.into_inner(),
                        503,
                        &serde_json::json!({
                            "error": "virtual_display_enable_failed",
                            "detail": err.to_string(),
                        }),
                    );
                }
            }
            if !has_available_mttvdd_target() {
                // Cold MttVDD enable + PnP arrival on multi-monitor GPUs can take >3s.
                for _ in 0..100 {
                    std::thread::sleep(Duration::from_millis(100));
                    if has_available_mttvdd_target() {
                        break;
                    }
                }
            }
        }
    }

    match apply_display_selection(&req, ctx.recovery.as_ref()) {
        Ok(outcome) => {
            if let (Some(w), Some(h)) = (req.width, req.height) {
                if let Some(selected) = outcome
                    .displays
                    .iter()
                    .find(|d| d.device_id == outcome.selected_display_id)
                {
                    let _ = ensure_physical_display_not_undersized(
                        selected,
                        w,
                        h,
                        req.refresh_rate,
                    );
                }
            }
            *ctx.selected_display_id
                .lock()
                .unwrap_or_else(|e| e.into_inner()) =
                Some(outcome.selected_display_id.clone());
            *ctx.exclusive_display
                .lock()
                .unwrap_or_else(|e| e.into_inner()) =
                req.exclusive_display.unwrap_or(false);
            if req.exclusive_display.unwrap_or(false) {
                *ctx.virtual_extension_active
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = false;
            }

            if let Some(fp) = peer_fp {
                let selected_windows_name = outcome
                    .displays
                    .iter()
                    .find(|d| d.device_id == outcome.selected_display_id)
                    .map(|d| d.windows_name.clone());
                let initial_output = if outcome.selected_display_id == "headless-fallback"
                    || outcome.selected_display_id.trim().is_empty()
                {
                    None
                } else {
                    Some(outcome.selected_display_id.clone())
                };
                let prepare_res = prepare_selected_output_with_retry(
                    ctx,
                    &request_id,
                    fp,
                    initial_output.as_deref(),
                    selected_windows_name.as_deref(),
                    outcome.displays.len(),
                    mode_str.as_deref(),
                );
                if let Err(err) = prepare_res {
                    let detail = err.to_string();
                    let can_fallback_unpinned =
                        device_id_trimmed.is_none() || outcome.displays.len() <= 1;
                    if !can_fallback_unpinned {
                        // A specific monitor was requested on a multi-monitor desktop; roll back
                        // any exclusive topology mutation before returning a re-selectable error.
                        if req.exclusive_display.unwrap_or(false) {
                            let _ = crate::display_topology::restore_available_physical_displays();
                            *ctx.exclusive_display
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = false;
                        }
                        let _ = crate::stream_admin::abort_stream_prepared(
                            host_fp,
                            &request_id,
                            fp,
                        );
                        let upstream = extract_upstream_http_status(&detail);
                        if upstream == Some(401) {
                            let mapped = classify_stream_admin_error(
                                &detail,
                                "display_lease_prepare_failed",
                            );
                            return write_json_response(
                                reader.into_inner(),
                                mapped.status,
                                &build_stream_admin_error_body(&mapped, &detail),
                            );
                        }
                        let status = if matches!(upstream, Some(400 | 409)) {
                            409
                        } else {
                            503
                        };
                        let code = if status == 409 {
                            "display_output_unavailable"
                        } else {
                            "display_lease_prepare_failed"
                        };
                        return write_json_response(
                            reader.into_inner(),
                            status,
                            &serde_json::json!({
                                "error": code,
                                "detail": detail,
                                "upstreamStatus": upstream,
                                "reselectDisplay": status == 409,
                            }),
                        );
                    }
                    if let Err(fallback_err) = ctx.prepare_display_lease_shared(
                        &request_id,
                        fp,
                        true,
                        None,
                        mode_str.as_deref(),
                        false,
                    ) {
                        if req.exclusive_display.unwrap_or(false) {
                            let _ = crate::display_topology::restore_available_physical_displays();
                            *ctx.exclusive_display
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = false;
                        }
                        let _ = crate::stream_admin::abort_stream_prepared(
                            host_fp,
                            &request_id,
                            fp,
                        );
                        let fb_detail = fallback_err.to_string();
                        let mapped = classify_stream_admin_error(
                            &fb_detail,
                            "display_lease_prepare_failed",
                        );
                        return write_json_response(
                            reader.into_inner(),
                            mapped.status,
                            &build_stream_admin_error_body(&mapped, &fb_detail),
                        );
                    }
                }
            }

            let body = serde_json::json!({
                "status": "ready",
                "requestId": request_id,
                "expiresAt": utc_rfc3339_plus_secs(45),
                "selectedDisplayId": outcome.selected_display_id,
            });
            write_json_response(reader.into_inner(), 200, &body)
        }
        Err(err) => {
            if req.exclusive_display.unwrap_or(false) {
                let _ = crate::display_topology::restore_available_physical_displays();
                *ctx.exclusive_display
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = false;
            }
            if let Some(fp) = peer_fp {
                let _ =
                    crate::stream_admin::abort_stream_prepared(host_fp, &request_id, fp);
            }
            let detail = err.to_string();
            let lower = detail.to_ascii_lowercase();
            let (status_code, err_code) = if lower.contains("does not support")
                || lower.contains("unsupported")
            {
                (409, "unsupported_display_mode")
            } else if lower.contains("recovering") {
                (409, "display_recovering")
            } else if lower.contains("recovery") {
                (409, "display_recovery_failed")
            } else if lower.contains("retained") {
                (409, "retained_application")
            } else {
                (503, "display_prepare_failed")
            };
            if let Some(r) = ctx.recovery.as_ref() {
                r.append_diag_line(&format!(
                    "PREPARE_ERR status={status_code} code={err_code} detail={detail}"
                ));
            }
            write_json_response(
                reader.into_inner(),
                status_code,
                &serde_json::json!({"error": err_code, "detail": detail}),
            )
        }
    }
}

pub(super) fn handle_displays_lease_route<S: Read + Write>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    content_length: usize,
    peer_ip: IpAddr,
    peer_fp: Option<&str>,
) -> std::io::Result<()> {
    if content_length < 2 || content_length > 1024 {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_lease"}),
        );
    }
    let mut buf = vec![0u8; content_length];
    reader.read_exact(&mut buf)?;
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct LeaseReq {
        request_id: String,
        action: String,
    }
    let Ok(req) = serde_json::from_slice::<LeaseReq>(&buf) else {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_lease"}),
        );
    };
    let owner = peer_fp.unwrap_or("unknown").to_string();
    let now = Instant::now();
    let ok = match req.action.as_str() {
        "acquire" | "renew" | "switch" | "keepalive" | "commit" => {
            let reserved_expires_at = now + DISPLAY_LEASE_TTL;
            let (acquired, prev_lease) = {
                let mut guard = ctx.lease.lock().unwrap_or_else(|e| e.into_inner());
                let conflict = guard
                    .as_ref()
                    .is_some_and(|l| l.expires_at > now && l.owner != owner);
                if conflict {
                    (false, None)
                } else {
                    let prev = guard.replace(ActiveDisplayLease {
                        owner: owner.clone(),
                        expires_at: reserved_expires_at,
                    });
                    (true, prev)
                }
            };
            if !acquired {
                false
            } else {
                if let Some(fp) = peer_fp {
                    if let Err(err) = ctx.arm_stream_launch(&req.request_id, fp, peer_ip) {
                        {
                            let mut guard =
                                ctx.lease.lock().unwrap_or_else(|e| e.into_inner());
                            if guard.as_ref().is_some_and(|l| {
                                l.owner == owner && l.expires_at == reserved_expires_at
                            }) {
                                *guard = prev_lease;
                            }
                        }
                        let detail = err.to_string();
                        let mapped =
                            classify_stream_admin_error(&detail, "stream_launch_arm_failed");
                        return write_json_response(
                            reader.into_inner(),
                            mapped.status,
                            &build_stream_admin_error_body(&mapped, &detail),
                        );
                    }
                }
                true
            }
        }
        "release" | "abort" => {
            let mut guard = ctx.lease.lock().unwrap_or_else(|e| e.into_inner());
            if guard.as_ref().is_some_and(|l| l.owner == owner) {
                *guard = None;
            }
            let has_active_lease = guard.as_ref().is_some_and(|l| l.expires_at > now);
            drop(guard);
            if let Some(fp) = peer_fp {
                let _ = crate::stream_admin::abort_stream_prepared(
                    Some(&ctx.host_fingerprint),
                    &req.request_id,
                    fp,
                );
            }
            // Only restore desktop when no unexpired companion lease remains AND
            // stream admin explicitly confirms idle (never treat admin poll errors as idle).
            // Run off the HTTP handler thread so slow SetDisplayConfig / VDD teardown
            // never causes client lease-release timeouts or blocks the next display switch.
            if !has_active_lease {
                enqueue_lease_repair(ctx.clone());
            }
            true
        }
        _ => {
            let _ = req.request_id;
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_lease"}),
            );
        }
    };
    write_json_response(
        reader.into_inner(),
        if ok { 200 } else { 409 },
        &serde_json::json!({"status": if ok { "accepted" } else { "conflict" }}),
    )
}

fn resolve_stream_host_output_id(
    ctx: &CompanionContext,
    windows_name: Option<&str>,
    expected_display_count: usize,
) -> Option<String> {
    let state = ctx.get_stream_state().ok()?;
    if let Some(wn) = windows_name.filter(|s| !s.is_empty()) {
        if let Some(found) = state
            .displays
            .iter()
            .find(|d| !d.display_name.is_empty() && d.display_name.eq_ignore_ascii_case(wn))
            .filter(|d| uuid::Uuid::parse_str(&d.device_id).is_ok())
        {
            return Some(found.device_id.clone());
        }
    }
    if expected_display_count == 1 && state.displays.len() == 1 {
        let only = &state.displays[0];
        if uuid::Uuid::parse_str(&only.device_id).is_ok() {
            return Some(only.device_id.clone());
        }
    }
    None
}

pub(super) fn prepare_selected_output_with_retry(
    ctx: &CompanionContext,
    request_id: &str,
    peer_fp: &str,
    initial_output: Option<&str>,
    windows_name: Option<&str>,
    expected_display_count: usize,
    mode: Option<&str>,
) -> anyhow::Result<bool> {
    let mut candidate = initial_output.map(str::to_owned);
    if candidate
        .as_deref()
        .is_some_and(|id| uuid::Uuid::parse_str(id).is_err())
    {
        candidate = resolve_stream_host_output_id(ctx, windows_name, expected_display_count);
    }
    let max_attempts = if candidate.is_some() { 5 } else { 1 };
    let mut last_err = None;
    for attempt in 0..max_attempts {
        match ctx.prepare_display_lease_shared(
            request_id,
            peer_fp,
            true,
            candidate.as_deref(),
            mode,
            false,
        ) {
            Ok(joined) => return Ok(joined),
            Err(err) => {
                let detail = err.to_string();
                let upstream = extract_upstream_http_status(&detail);
                last_err = Some(err);
                if upstream != Some(400) || attempt + 1 >= max_attempts {
                    break;
                }
                if !cfg!(test) {
                    std::thread::sleep(Duration::from_millis(200));
                }
                if let Some(refreshed) =
                    resolve_stream_host_output_id(ctx, windows_name, expected_display_count)
                {
                    candidate = Some(refreshed);
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("display_lease_prepare_failed")))
}

fn enqueue_lease_repair(ctx: CompanionContext) {
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    const MAX_REPAIR_RETRIES: u32 = 15;
    const REPAIR_RETRY_DELAY: Duration = Duration::from_millis(200);
    type QueueState = Arc<(Mutex<Option<(CompanionContext, u32)>>, Condvar)>;
    static REPAIR_QUEUE: OnceLock<QueueState> = OnceLock::new();
    let pair = REPAIR_QUEUE.get_or_init(|| {
        let state = Arc::new((Mutex::new(None::<(CompanionContext, u32)>), Condvar::new()));
        let bg_state = Arc::clone(&state);
        if let Err(err) = std::thread::Builder::new()
            .name("piulink-lease-repair".to_string())
            .spawn(move || {
                let (lock, cvar) = &*bg_state;
                loop {
                    let next_item = {
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while guard.is_none() {
                            guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                        guard.take()
                    };
                    let Some((ctx_bg, retries)) = next_item else { continue };
                    if ctx_bg.has_active_lease() {
                        continue;
                    }
                    let confirmed_idle =
                        matches!(ctx_bg.get_stream_state(), Ok(s) if !s.is_busy());
                    if !confirmed_idle {
                        if retries < MAX_REPAIR_RETRIES {
                            {
                                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                                if guard.is_none() {
                                    *guard = Some((ctx_bg, retries + 1));
                                }
                            }
                            std::thread::sleep(REPAIR_RETRY_DELAY);
                        }
                        continue;
                    }
                    let Some(_display_guard) = ctx_bg.try_lock_session_displays() else {
                        if retries < MAX_REPAIR_RETRIES {
                            {
                                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                                if guard.is_none() {
                                    *guard = Some((ctx_bg, retries + 1));
                                }
                            }
                            std::thread::sleep(REPAIR_RETRY_DELAY);
                        }
                        continue;
                    };
                    if !ctx_bg.has_active_lease() {
                        *ctx_bg
                            .selected_display_id
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                        *ctx_bg
                            .exclusive_display
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = false;
                        *ctx_bg
                            .virtual_extension_active
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = false;
                        if let Some(r) = ctx_bg.recovery.as_ref() {
                            let _ = r.repair_desktop();
                        }
                    }
                }
            })
        {
            eprintln!("WARN: failed to spawn piulink-lease-repair thread: {err}");
        }
        state
    });
    let mut guard = pair.0.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some((ctx, 0));
    pair.1.notify_one();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::net::Ipv4Addr;
    use std::sync::Arc;

    struct MemoryStream {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl MemoryStream {
        fn new(body: &[u8]) -> Self {
            Self {
                input: Cursor::new(body.to_vec()),
                output: Vec::new(),
            }
        }

        fn parse_response(&self) -> (u16, serde_json::Value) {
            let text = String::from_utf8_lossy(&self.output);
            let status = text
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(0);
            let body = text
                .split_once("\r\n\r\n")
                .map(|(_, b)| b)
                .unwrap_or("{}");
            let json: serde_json::Value =
                serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
            (status, json)
        }
    }

    impl Read for MemoryStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for MemoryStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.output.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn classify_stream_admin_error_splits_401_from_503_and_409() {
        let mapped_401 = classify_stream_admin_error(
            "Stream admin /api/piulink/device-access failed with HTTP 401: {\"status\":false}",
            "stream_launch_arm_failed",
        );
        assert_eq!(mapped_401.status, 502);
        assert_eq!(mapped_401.code, "stream_admin_auth_failed");
        assert_eq!(mapped_401.upstream, Some(401));
        assert!(mapped_401
            .message
            .is_some_and(|m| m.contains("凭据不同步") && m.contains("PiuLink Host")));

        let mapped_409 = classify_stream_admin_error(
            "Stream admin /api/piulink/device-access failed with HTTP 409: busy",
            "stream_launch_arm_failed",
        );
        assert_eq!(mapped_409.status, 409);
        assert_eq!(mapped_409.code, "stream_active");
        assert_eq!(mapped_409.upstream, Some(409));
        assert_eq!(mapped_409.message, None);

        let mapped_500 = classify_stream_admin_error(
            "Stream admin /api/piulink/device-access failed with HTTP 500: boom",
            "stream_launch_arm_failed",
        );
        assert_eq!(mapped_500.status, 503);
        assert_eq!(mapped_500.code, "stream_launch_arm_failed");
        assert_eq!(mapped_500.upstream, Some(500));
        assert_eq!(mapped_500.message, None);
    }

    #[test]
    fn displays_select_and_lease_return_stream_admin_auth_failed_on_upstream_401() {
        let mut ctx = CompanionContext::new("HOST-FP");
        ctx.test_arm_stream_launch = Some(Arc::new(|_, _, _| {
            anyhow::bail!(
                "Stream admin /api/piulink/device-access failed with HTTP 401: {{\"status\":false}}"
            )
        }));

        let select_body = br#"{"requestId":"11111111-1111-4111-8111-111111111111"}"#;
        let mut select_stream = MemoryStream::new(select_body);
        handle_displays_select_route(
            &ctx,
            BufReader::new(&mut select_stream),
            select_body.len(),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            Some("PEER-FP"),
        )
        .unwrap();
        let (status, json) = select_stream.parse_response();
        assert_eq!(status, 502);
        assert_eq!(json["error"], "stream_admin_auth_failed");
        assert_eq!(json["upstreamStatus"], 401);
        assert!(json["message"]
            .as_str()
            .is_some_and(|m| m.contains("凭据不同步")));

        let lease_body = br#"{"requestId":"11111111-1111-4111-8111-111111111111","action":"acquire"}"#;
        let mut lease_stream = MemoryStream::new(lease_body);
        handle_displays_lease_route(
            &ctx,
            BufReader::new(&mut lease_stream),
            lease_body.len(),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            Some("PEER-FP"),
        )
        .unwrap();
        let (lease_status, lease_json) = lease_stream.parse_response();
        assert_eq!(lease_status, 502);
        assert_eq!(lease_json["error"], "stream_admin_auth_failed");
        assert_eq!(lease_json["upstreamStatus"], 401);
        assert!(lease_json["message"]
            .as_str()
            .is_some_and(|m| m.contains("凭据不同步")));
    }
}
