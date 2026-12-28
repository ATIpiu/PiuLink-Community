use super::redact::{
    redact_diag_description, redact_diag_line, MAX_DIAG_DESCRIPTION_CHARS, MAX_DIAG_LINE_CHARS,
};
use super::write_json_response;
use crate::companion::types::MAX_HTTP_BODY_BYTES;
use std::io::{BufReader, Read, Write};

pub const DEFAULT_DIAGNOSTICS_ENDPOINTS: [&str; 2] = [
    "https://piulink.atipiu.org:8443/piulink/v1/diagnostics",
    "https://atipiu.org:8443/piulink/v1/diagnostics",
];

const MAX_DIAG_LOG_TAIL_BYTES: u64 = 32 * 1024;
const MAX_DIAG_LOG_EVENTS: usize = 64;

pub(super) fn sanitize_diag_token(raw: &str, fallback: &str) -> String {
    let sanitized: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(64)
        .collect();
    if sanitized.is_empty() {
        fallback.to_string()
    } else {
        sanitized
    }
}

fn component_state_label(state: crate::models::ComponentState) -> &'static str {
    match state {
        crate::models::ComponentState::Ready => "ready",
        crate::models::ComponentState::Missing => "missing",
        crate::models::ComponentState::Stopped => "stopped",
        crate::models::ComponentState::NeedsAttention => "needs_attention",
        crate::models::ComponentState::Unknown => "unknown",
    }
}

fn gpu_vendor_label(vendor: crate::models::GpuVendor) -> &'static str {
    match vendor {
        crate::models::GpuVendor::Nvidia => "nvidia",
        crate::models::GpuVendor::Amd => "amd",
        crate::models::GpuVendor::Intel => "intel",
        crate::models::GpuVendor::Unknown => "unknown",
    }
}

fn read_log_tail_lines(path: &std::path::Path, max_bytes: u64) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len == 0 {
        return Vec::new();
    }
    let start = len.saturating_sub(max_bytes);
    if start > 0 && file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut buf = Vec::new();
    if file.read_to_end(&mut buf).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    lines
        .into_iter()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(redact_diag_line)
        .collect()
}

fn infer_log_level(line: &str, is_crash: bool) -> &'static str {
    if is_crash {
        return "error";
    }
    let lower = line.to_ascii_lowercase();
    if lower.contains("error") || lower.contains("panic") || lower.contains("fatal") {
        "error"
    } else if lower.contains("warn") || lower.contains("fail") || lower.contains("timeout") {
        "warning"
    } else {
        "info"
    }
}

fn push_unique_diag_candidate(
    candidates: &mut Vec<(&'static str, std::path::PathBuf, bool)>,
    label: &'static str,
    path: std::path::PathBuf,
    is_crash: bool,
) {
    if !candidates.iter().any(|(_, existing, _)| existing == &path) {
        candidates.push((label, path, is_crash));
    }
}

pub fn collect_host_log_tail_events_for_config(
    config: &crate::config::HostConfig,
    explicit_data_dir: bool,
    now_sec: u64,
) -> Vec<serde_json::Value> {
    let mut candidates: Vec<(&'static str, std::path::PathBuf, bool)> = Vec::new();
    push_unique_diag_candidate(
        &mut candidates,
        "service-crash.log",
        config.root_dir.join("service-crash.log"),
        true,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "service-crash.log",
        config.root_dir.join("logs").join("service-crash.log"),
        true,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "prelogin-host.log",
        config.root_dir.join("logs").join("prelogin-host.log"),
        false,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "stream-host.log",
        config.root_dir.join("logs").join("stream-host.log"),
        false,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "stream-host.log",
        config.root_dir.join("stream-host.log"),
        false,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "host.log",
        config.root_dir.join("logs").join("host.log"),
        false,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "host.log",
        config.root_dir.join("host.log"),
        false,
    );
    push_unique_diag_candidate(
        &mut candidates,
        "display-recovery.log",
        config.root_dir.join("display-recovery.log"),
        false,
    );

    if !explicit_data_dir {
        #[cfg(target_os = "windows")]
        {
            if let Some(program_data) = std::env::var_os("ProgramData") {
                let base = std::path::PathBuf::from(program_data).join("PiuLink");
                push_unique_diag_candidate(
                    &mut candidates,
                    "service-crash.log",
                    base.join("service-crash.log"),
                    true,
                );
                push_unique_diag_candidate(
                    &mut candidates,
                    "prelogin-host.log",
                    base.join("logs").join("prelogin-host.log"),
                    false,
                );
            }
            if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
                let base = std::path::PathBuf::from(local_app_data)
                    .join("ATIPiu Labs")
                    .join("PiuLink Host")
                    .join("logs");
                push_unique_diag_candidate(
                    &mut candidates,
                    "stream-host.log",
                    base.join("stream-host.log"),
                    false,
                );
                push_unique_diag_candidate(&mut candidates, "host.log", base.join("host.log"), false);
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(home) = std::env::var_os("HOME") {
                let base = std::path::PathBuf::from(home)
                    .join("Library")
                    .join("Logs")
                    .join("PiuLink");
                push_unique_diag_candidate(&mut candidates, "host.log", base.join("host.log"), false);
                push_unique_diag_candidate(
                    &mut candidates,
                    "stream.log",
                    base.join("stream.log"),
                    false,
                );
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if let Some(state_home) = std::env::var_os("XDG_STATE_HOME") {
                let base = std::path::PathBuf::from(state_home).join("piulink");
                push_unique_diag_candidate(&mut candidates, "host.log", base.join("host.log"), false);
            } else if let Some(home) = std::env::var_os("HOME") {
                let base = std::path::PathBuf::from(home)
                    .join(".local")
                    .join("state")
                    .join("piulink");
                push_unique_diag_candidate(&mut candidates, "host.log", base.join("host.log"), false);
            }
        }
    }

    let mut events = Vec::new();
    for (label, path, is_crash) in candidates {
        let lines = read_log_tail_lines(&path, MAX_DIAG_LOG_TAIL_BYTES);
        let take_n = lines.len().min(MAX_DIAG_LOG_EVENTS / 2);
        let skip_n = lines.len().saturating_sub(take_n);
        for line in lines.into_iter().skip(skip_n) {
            let detail = format!("[{label}] {line}")
                .chars()
                .take(MAX_DIAG_LINE_CHARS)
                .collect::<String>();
            events.push(serde_json::json!({
                "time": now_sec,
                "code": if is_crash { "host.crash" } else { "host.log" },
                "level": infer_log_level(&line, is_crash),
                "detail": detail,
            }));
        }
    }
    if events.len() > MAX_DIAG_LOG_EVENTS {
        let drop_n = events.len() - MAX_DIAG_LOG_EVENTS;
        events.drain(0..drop_n);
    }
    events
}

pub fn collect_host_log_tail_events(now_sec: u64) -> Vec<serde_json::Value> {
    collect_host_log_tail_events_for_config(&crate::config::HostConfig::default(), false, now_sec)
}

fn normalize_diag_version(raw: &str) -> String {
    let mut v = raw.trim();
    v = v
        .strip_prefix('v')
        .or_else(|| v.strip_prefix('V'))
        .unwrap_or(v);
    if let Some(idx) = v.find(['-', '+']) {
        if idx > 0 {
            v = &v[..idx];
        }
    }
    let parts: Vec<&str> = v.split('.').collect();
    let valid = parts.len() == 3
        && (1..=4).contains(&parts[0].len())
        && (1..=4).contains(&parts[1].len())
        && (1..=5).contains(&parts[2].len())
        && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()));
    if valid {
        v.to_string()
    } else {
        env!("CARGO_PKG_VERSION").to_string()
    }
}

pub fn build_host_diagnostics_upload_payload(
    now_sec: u64,
    host_platform: &str,
    host_version: &str,
    correlation_id: Option<&str>,
    user_description: Option<&str>,
    snapshot: &crate::models::HostSnapshot,
    extra_events: Vec<serde_json::Value>,
) -> serde_json::Value {
    let corr = correlation_id
        .map(|c| sanitize_diag_token(c, ""))
        .unwrap_or_default();
    let clean_desc = user_description
        .map(redact_diag_description)
        .unwrap_or_default();
    let description_raw = match (!corr.is_empty(), !clean_desc.is_empty()) {
        (true, true) => format!("[correlate={corr}] {clean_desc}"),
        (true, false) => format!("host-upload correlation={corr}"),
        (false, true) => clean_desc,
        (false, false) => "host-cli-upload".to_string(),
    };
    let description: String = description_raw
        .chars()
        .take(MAX_DIAG_DESCRIPTION_CHARS)
        .collect();
    let snap_detail = if corr.is_empty() {
        "host_cli_upload".to_string()
    } else {
        format!("host_cli_upload correlation={corr}")
    };
    build_diagnostics_payload_core(
        now_sec,
        host_platform,
        &normalize_diag_version(host_version),
        &description,
        &snap_detail,
        snapshot,
        extra_events,
    )
}

fn build_diagnostics_payload_core(
    now_sec: u64,
    host_platform: &str,
    version: &str,
    description: &str,
    snapshot_detail: &str,
    snapshot: &crate::models::HostSnapshot,
    extra_events: Vec<serde_json::Value>,
) -> serde_json::Value {
    let arch = sanitize_diag_token(&snapshot.architecture, "unknown");
    let engine_state = component_state_label(snapshot.sunshine.state);
    let endpoint_state = snapshot
        .sunshine_endpoint
        .as_ref()
        .map(|c| component_state_label(c.state))
        .unwrap_or("unknown");
    let display_state = snapshot
        .display
        .as_ref()
        .map(|c| component_state_label(c.state))
        .unwrap_or("unknown");
    let display_code = snapshot
        .display
        .as_ref()
        .and_then(|c| c.code.as_deref())
        .map(|code| sanitize_diag_token(code, "none"))
        .unwrap_or_else(|| "none".to_string());
    let tailscale_state = component_state_label(snapshot.tailscale.state);
    let firewall_state = snapshot
        .firewall
        .as_ref()
        .map(|c| component_state_label(c.state))
        .unwrap_or("unknown");
    let gpu_vendors: Vec<&'static str> = snapshot
        .gpus
        .iter()
        .map(|g| gpu_vendor_label(g.vendor))
        .collect();
    let gpu_vendors_str = if gpu_vendors.is_empty() {
        "none".to_string()
    } else {
        gpu_vendors.join(",")
    };
    let health_level = if snapshot.sunshine.is_ready()
        && snapshot
            .display
            .as_ref()
            .map_or(true, crate::models::ComponentHealth::is_ready)
    {
        "info"
    } else {
        "warn"
    };

    let mut events = vec![
        serde_json::json!({
            "time": now_sec,
            "code": "diag.snapshot",
            "level": "info",
            "detail": snapshot_detail,
        }),
        serde_json::json!({
            "time": now_sec,
            "code": "host.health",
            "level": health_level,
            "detail": format!(
                "arch={} engine={} endpoint={} display={} display_code={} tailscale={} firewall={} gpu_count={} gpu_vendors={} has_lan={} has_overlay={}",
                arch,
                engine_state,
                endpoint_state,
                display_state,
                display_code,
                tailscale_state,
                firewall_state,
                snapshot.gpus.len(),
                gpu_vendors_str,
                !snapshot.lan_addresses.is_empty(),
                snapshot.overlay_ready()
            ),
        }),
    ];
    events.extend(extra_events.into_iter().take(MAX_DIAG_LOG_EVENTS));

    serde_json::json!({
        "schema": 1,
        "platform": host_platform,
        "version": version,
        "description": description,
        "events": events,
    })
}

pub fn parse_diagnostics_receipt(raw_body: &str) -> anyhow::Result<String> {
    let trimmed = raw_body.trim();
    let is_valid_receipt = |s: &str| s.len() == 20 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if is_valid_receipt(trimmed) {
        return Ok(trimmed.to_ascii_lowercase());
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        for key in ["receipt", "id"] {
            if let Some(candidate) = val.get(key).and_then(|v| v.as_str()).map(str::trim) {
                if is_valid_receipt(candidate) {
                    return Ok(candidate.to_ascii_lowercase());
                }
            }
        }
    }
    anyhow::bail!("Diagnostics service did not return a valid 20-character hex receipt ID")
}

pub fn upload_diagnostics_payload_to_endpoints(
    payload_json: &str,
    endpoints: &[&str],
) -> anyhow::Result<String> {
    if endpoints.is_empty() {
        anyhow::bail!("No diagnostics upload endpoints configured");
    }
    let cfg = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .http_status_as_error(false)
        .build();
    let agent = ureq::Agent::new_with_config(cfg);
    let mut last_failure: Option<String> = None;
    for endpoint in endpoints {
        match agent
            .post(*endpoint)
            .header("Content-Type", "application/json")
            .header("User-Agent", "PiuLink-Host-Diag")
            .send(payload_json)
        {
            Ok(mut resp) if resp.status().is_success() => {
                let body = resp.body_mut().read_to_string().unwrap_or_default();
                match parse_diagnostics_receipt(&body) {
                    Ok(receipt) => return Ok(receipt),
                    Err(err) => {
                        last_failure = Some(format!("{err} ({endpoint})"));
                    }
                }
            }
            Ok(mut resp) => {
                let status = resp.status();
                let detail = resp
                    .body_mut()
                    .read_to_string()
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if detail.is_empty() {
                    last_failure = Some(format!("HTTP {status} from {endpoint}"));
                } else {
                    last_failure = Some(format!("HTTP {status} from {endpoint}: {detail}"));
                }
            }
            Err(err) => {
                last_failure = Some(format!("{err} ({endpoint})"));
            }
        }
    }
    anyhow::bail!(
        "Failed to upload host diagnostics report: {}",
        last_failure.unwrap_or_else(|| "unknown error".to_string())
    )
}

pub fn upload_diagnostics_payload(payload_json: &str) -> anyhow::Result<String> {
    upload_diagnostics_payload_to_endpoints(payload_json, &DEFAULT_DIAGNOSTICS_ENDPOINTS)
}

#[cfg(test)]
pub(super) fn build_joint_diagnostics_payload(
    now_sec: u64,
    host_platform: &str,
    correlation_id: &str,
    client_platform: &str,
    client_report_id: &str,
    snapshot: &crate::models::HostSnapshot,
) -> serde_json::Value {
    build_joint_diagnostics_payload_with_logs(
        now_sec,
        host_platform,
        env!("CARGO_PKG_VERSION"),
        correlation_id,
        client_platform,
        client_report_id,
        snapshot,
        Vec::new(),
    )
}

pub(super) fn build_joint_diagnostics_payload_with_logs(
    now_sec: u64,
    host_platform: &str,
    host_version: &str,
    correlation_id: &str,
    client_platform: &str,
    client_report_id: &str,
    snapshot: &crate::models::HostSnapshot,
    extra_events: Vec<serde_json::Value>,
) -> serde_json::Value {
    let corr = sanitize_diag_token(correlation_id, "");
    let client = sanitize_diag_token(client_platform, "unknown");
    let report = sanitize_diag_token(client_report_id, &corr);
    let snap_detail = format!(
        "joint_upload correlation={} client={} client_report={}",
        corr, client, report
    );
    let desc = format!(
        "joint-upload correlation={} client={} clientReport={}",
        corr, client, report
    );
    build_diagnostics_payload_core(
        now_sec,
        host_platform,
        &normalize_diag_version(host_version),
        &desc,
        &snap_detail,
        snapshot,
        extra_events,
    )
}

pub(super) fn handle_joint_diagnostics_upload_route<S: Read + Write>(
    ctx: &crate::companion::context::CompanionContext,
    mut reader: BufReader<S>,
    content_length: usize,
    paired_tls: bool,
) -> std::io::Result<()> {
    if !paired_tls {
        if content_length > 0 && content_length <= MAX_HTTP_BODY_BYTES {
            let mut drain = vec![0u8; content_length];
            let _ = reader.read_exact(&mut drain);
        }
        return write_json_response(
            &mut reader.into_inner(),
            403,
            &serde_json::json!({"error": "paired_tls_required"}),
        );
    }
    let body = if content_length > 0 && content_length <= 8192 {
        let mut buf = vec![0u8; content_length];
        reader.read_exact(&mut buf)?;
        buf
    } else {
        Vec::new()
    };
    let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    let correlation_id = sanitize_diag_token(
        parsed
            .get("correlationId")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        "",
    );
    let client_platform = sanitize_diag_token(
        parsed
            .get("clientPlatform")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown"),
        "unknown",
    );
    let client_report_id = sanitize_diag_token(
        parsed
            .get("clientReportId")
            .and_then(|v| v.as_str())
            .unwrap_or(&correlation_id),
        &correlation_id,
    );

    let host_platform = if cfg!(target_os = "windows") {
        "windows-host"
    } else if cfg!(target_os = "macos") {
        "macos-host"
    } else {
        "linux-host"
    };
    let corr_bg = correlation_id.clone();
    let host_version_bg = ctx.host_version.clone();
    std::thread::Builder::new()
        .name("piulink-host-joint-diag".into())
        .spawn(move || {
            let now_sec = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let snapshot = crate::diagnostics::HostDiagnosticsService::default().check();
            let log_events = collect_host_log_tail_events(now_sec);
            let payload = build_joint_diagnostics_payload_with_logs(
                now_sec,
                host_platform,
                &host_version_bg,
                &corr_bg,
                &client_platform,
                &client_report_id,
                &snapshot,
                log_events,
            )
            .to_string();
            let cfg = ureq::Agent::config_builder()
                .timeout_global(Some(std::time::Duration::from_secs(10)))
                .http_status_as_error(false)
                .build();
            let agent = ureq::Agent::new_with_config(cfg);
            let endpoints = [
                "https://piulink.atipiu.org:8443/piulink/v1/diagnostics",
                "https://atipiu.org:8443/piulink/v1/diagnostics",
            ];
            let mut last_failure: Option<String> = None;
            for endpoint in endpoints {
                match agent
                    .post(endpoint)
                    .header("Content-Type", "application/json")
                    .header("User-Agent", "PiuLink-Host-JointDiag")
                    .send(payload.as_str())
                {
                    Ok(resp) if resp.status().is_success() => {
                        last_failure = None;
                        break;
                    }
                    Ok(resp) => {
                        last_failure = Some(format!("HTTP {} from {endpoint}", resp.status()));
                    }
                    Err(err) => {
                        last_failure = Some(format!("{err} ({endpoint})"));
                    }
                }
            }
            if let Some(detail) = last_failure {
                eprintln!(
                    "[piulink-host] joint diagnostics upload failed for correlation={corr_bg}: {detail}"
                );
            }
        })
        .ok();

    write_json_response(
        &mut reader.into_inner(),
        200,
        &serde_json::json!({
            "ok": true,
            "accepted": true,
            "correlationId": correlation_id,
            "hostPlatform": host_platform,
        }),
    )
}
