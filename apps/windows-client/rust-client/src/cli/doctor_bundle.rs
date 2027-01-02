use super::{
    diagnostics::{filter_error_warn_events, filter_stream_events},
    exe_path, outln, print_json,
    telemetry::{
        client_local_data_dir, collect_stream_trace_files, format_hud_summary_line, hud_log_path,
        read_hud_log_file, trace_status_json, HudLogData, TraceFilesSummary,
    },
    Error,
};
use crate::{devices::cli as profiles, settings};
use serde::Serialize;
use serde_json::json;
use std::{path::PathBuf, time::Duration};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DoctorFinding {
    pub code: String,
    pub severity: &'static str,
    pub summary: String,
    pub suggested_command: String,
}

pub(super) fn evaluate_doctor_health(
    saved_host_count: usize,
    hud_latest: Option<&serde_json::Value>,
    error_warn_events: &[serde_json::Value],
) -> (&'static str, Vec<DoctorFinding>) {
    let mut findings = Vec::new();

    if saved_host_count == 0 {
        findings.push(DoctorFinding {
            code: "client.no_saved_hosts".into(),
            severity: "info",
            summary: "No saved Host profiles are configured on this client yet.".into(),
            suggested_command: "piulink discover --json".into(),
        });
    }

    if let Some(latest) = hud_latest.filter(|v| v.is_object()) {
        if let Some(enc) = latest.get("host_encode_ms").and_then(serde_json::Value::as_f64) {
            if enc > 16.0 {
                findings.push(DoctorFinding {
                    code: "hud.high_host_encode_latency".into(),
                    severity: "error",
                    summary: format!(
                        "Host encode latency is critically high ({enc:.1} ms > 16.0 ms)."
                    ),
                    suggested_command: "piulink-host doctor --json".into(),
                });
            } else if enc > 8.0 {
                findings.push(DoctorFinding {
                    code: "hud.elevated_host_encode_latency".into(),
                    severity: "warning",
                    summary: format!("Host encode latency is elevated ({enc:.1} ms > 8.0 ms)."),
                    suggested_command: "piulink-host stream-log --lines 30 --json".into(),
                });
            }
        }
        if let Some(dec) = latest.get("avg_decode_ms").and_then(serde_json::Value::as_f64) {
            if dec > 12.0 {
                findings.push(DoctorFinding {
                    code: "hud.high_client_decode_latency".into(),
                    severity: "error",
                    summary: format!(
                        "Client video decode latency is critically high ({dec:.1} ms > 12.0 ms)."
                    ),
                    suggested_command: "piulink prefs show --json".into(),
                });
            } else if dec > 6.0 {
                findings.push(DoctorFinding {
                    code: "hud.elevated_client_decode_latency".into(),
                    severity: "warning",
                    summary: format!(
                        "Client video decode latency is elevated ({dec:.1} ms > 6.0 ms)."
                    ),
                    suggested_command: "piulink prefs show --json".into(),
                });
            }
        }
        if let Some(q) = latest
            .get("queue_render_ms")
            .and_then(serde_json::Value::as_f64)
        {
            if q > 20.0 {
                findings.push(DoctorFinding {
                    code: "hud.high_render_queue_latency".into(),
                    severity: "error",
                    summary: format!(
                        "Client render queue latency is critically high ({q:.1} ms > 20.0 ms)."
                    ),
                    suggested_command: "piulink trace-log --lines 30 --json".into(),
                });
            } else if q > 10.0 {
                findings.push(DoctorFinding {
                    code: "hud.elevated_render_queue_latency".into(),
                    severity: "warning",
                    summary: format!(
                        "Client render queue latency is elevated ({q:.1} ms > 10.0 ms)."
                    ),
                    suggested_command: "piulink hud-log --lines 20 --json".into(),
                });
            }
        }
        if let Some(rtt) = latest.get("rtt_ms").and_then(serde_json::Value::as_f64) {
            if rtt > 80.0 {
                findings.push(DoctorFinding {
                    code: "hud.high_network_rtt".into(),
                    severity: "error",
                    summary: format!("Stream round-trip latency is high ({rtt:.0} ms > 80 ms)."),
                    suggested_command: "piulink routes --probe-all --json".into(),
                });
            } else if rtt > 35.0 {
                findings.push(DoctorFinding {
                    code: "hud.elevated_network_rtt".into(),
                    severity: "warning",
                    summary: format!(
                        "Stream round-trip latency is elevated ({rtt:.0} ms > 35 ms)."
                    ),
                    suggested_command: "piulink qos-probe --json".into(),
                });
            }
        }
    }

    let mut auth_tls_sev: Option<&'static str> = None;
    let mut connect_timeout_sev: Option<&'static str> = None;
    let mut decoder_sev: Option<&'static str> = None;
    let mut tunnel_sev: Option<&'static str> = None;
    let mut other_sev: Option<&'static str> = None;

    let bump_sev = |slot: &mut Option<&'static str>, is_err: bool| {
        let next = if is_err { "error" } else { "warning" };
        if *slot != Some("error") {
            *slot = Some(next);
        }
    };

    for ev in error_warn_events {
        let is_err = ev
            .get("level")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|l| matches!(l.to_ascii_lowercase().as_str(), "error" | "err"));
        let text = ev.to_string().to_ascii_lowercase();
        if text.contains("tls")
            || text.contains("rejected")
            || text.contains("fingerprint")
            || text.contains("cert")
            || text.contains("auth")
        {
            bump_sev(&mut auth_tls_sev, is_err);
        } else if text.contains("connect")
            || text.contains("timeout")
            || text.contains("unreachable")
            || text.contains("refused")
        {
            bump_sev(&mut connect_timeout_sev, is_err);
        } else if text.contains("decode")
            || text.contains("codec")
            || text.contains("stream")
            || text.contains("video")
        {
            bump_sev(&mut decoder_sev, is_err);
        } else if text.contains("tunnel")
            || text.contains("stun")
            || text.contains("ice")
            || text.contains("invite")
            || text.contains("rendezvous")
        {
            bump_sev(&mut tunnel_sev, is_err);
        } else {
            bump_sev(&mut other_sev, is_err);
        }
    }

    if let Some(severity) = auth_tls_sev {
        findings.push(DoctorFinding {
            code: "events.connect_auth_or_tls".into(),
            severity,
            summary: "Recent connection TLS, identity verification, or authorization failures were recorded.".into(),
            suggested_command: "piulink logs --lines 30 --json".into(),
        });
    }
    if let Some(severity) = connect_timeout_sev {
        findings.push(DoctorFinding {
            code: "events.connect_timeout_or_unreachable".into(),
            severity,
            summary: "Recent Host connection timeouts or unreachable errors were recorded.".into(),
            suggested_command: "piulink routes --probe-all --json".into(),
        });
    }
    if let Some(severity) = decoder_sev {
        findings.push(DoctorFinding {
            code: "events.stream_or_decoder".into(),
            severity,
            summary: "Recent stream pipeline or video decoder issues were recorded.".into(),
            suggested_command: "piulink stream-stats --json".into(),
        });
    }
    if let Some(severity) = tunnel_sev {
        findings.push(DoctorFinding {
            code: "events.tunnel_or_nat".into(),
            severity,
            summary: "Recent P2P tunnel, STUN, or invitation traversal issues were recorded.".into(),
            suggested_command: "piulink tunnel --json".into(),
        });
    }
    if let Some(severity) = other_sev {
        findings.push(DoctorFinding {
            code: "events.recent_errors_or_warnings".into(),
            severity,
            summary: format!(
                "{} recent client diagnostic warning/error event(s) were recorded.",
                error_warn_events.len()
            ),
            suggested_command: "piulink logs --lines 30 --json".into(),
        });
    }

    let overall_status = if findings.iter().any(|f| f.severity == "error") {
        "unhealthy"
    } else if findings.iter().any(|f| f.severity == "warning") {
        "degraded"
    } else {
        "healthy"
    };
    (overall_status, findings)
}

pub(super) fn doctor_exit_code(overall_status: &str, strict_exit: bool) -> u8 {
    if !strict_exit {
        return 0;
    }
    match overall_status {
        "healthy" => 0,
        "degraded" => 4,
        "unhealthy" => 3,
        _ => 3,
    }
}

pub(crate) fn doctor_report_json() -> serde_json::Value {
    redact_bundle_json(build_doctor_json())
}

pub(super) fn doctor_cmd(options: &[&str], json_output: bool) -> Result<u8, Error> {
    let mut strict_exit = false;
    for &opt in options {
        if opt == "--strict-exit" {
            strict_exit = true;
        } else {
            return Err(Error::Usage(
                "Usage: piulink doctor [--strict-exit] [--json]".into(),
            ));
        }
    }

    let report = doctor_report_json();
    let overall_status = report["overallStatus"].as_str().unwrap_or("healthy");
    if json_output {
        print_json(&report)?;
    } else {
        outln(format_args!(
            "=== PiuLink Client Doctor [{}] ===",
            overall_status.to_ascii_uppercase()
        ))?;
        outln(format_args!(
            "Version: {} ({}/{}) | Saved hosts: {} | Custom port: {} | Trace: {}",
            report["version"].as_str().unwrap_or(""),
            report["platform"].as_str().unwrap_or(""),
            report["arch"].as_str().unwrap_or(""),
            report["savedHostCount"].as_u64().unwrap_or(0),
            report["customPort"]
                .as_u64()
                .map_or_else(|| "default (48989)".to_string(), |p| p.to_string()),
            if report["trace"]["enabled"].as_bool().unwrap_or(false) {
                "ON"
            } else {
                "OFF"
            }
        ))?;
        if !report["hud"]["latest"].is_null() {
            outln(format_args!(
                "Latest HUD: {}",
                format_hud_summary_line(&report["hud"]["latest"])
            ))?;
        } else {
            outln(format_args!(
                "Latest HUD: none (exists={})",
                report["hud"]["exists"].as_bool().unwrap_or(false)
            ))?;
        }
        outln(format_args!(
            "Recent stream events: {} | ERROR/WARN events: {}",
            report["streamStats"]["count"].as_u64().unwrap_or(0),
            report["errorWarnEvents"]["count"].as_u64().unwrap_or(0)
        ))?;
        if let Some(findings) = report["findings"].as_array() {
            for f in findings {
                outln(format_args!(
                    "  [{}] {}: {} (try: {})",
                    f["severity"].as_str().unwrap_or("info"),
                    f["code"].as_str().unwrap_or(""),
                    f["summary"].as_str().unwrap_or(""),
                    f["suggestedCommand"].as_str().unwrap_or("")
                ))?;
            }
        }
    }
    Ok(doctor_exit_code(overall_status, strict_exit))
}

pub(super) fn build_doctor_json() -> serde_json::Value {
    let exe = exe_path();
    let version = settings::installed_version_label(&exe);
    let env = settings::diagnostic_env_summary();
    let saved_count = profiles::hosts().map(|list| list.len()).unwrap_or(0);
    let custom_port = crate::devices::custom_port();
    let all_events = settings::diagnostic_events_json();
    let stream_events = filter_stream_events(&all_events, 10);
    let error_warn_events = filter_error_warn_events(&all_events, 20);
    let hud_path = hud_log_path();
    let hud_data = match hud_path.as_deref() {
        Some(p) => read_hud_log_file(p, 20),
        None => HudLogData {
            exists: false,
            records: Vec::new(),
            latest: None,
        },
    };
    let trace = trace_status_json();
    let (overall_status, findings) =
        evaluate_doctor_health(saved_count, hud_data.latest.as_ref(), &error_warn_events);
    json!({
        "overallStatus": overall_status,
        "findings": findings,
        "version": version,
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "env": env,
        "savedHostCount": saved_count,
        "customPort": custom_port,
        "hud": {
            "exists": hud_data.exists,
            "path": hud_path.as_ref().map(|p| p.display().to_string()),
            "latest": hud_data.latest,
        },
        "streamStats": {
            "count": stream_events.len(),
            "events": stream_events,
        },
        "errorWarnEvents": {
            "count": error_warn_events.len(),
            "events": error_warn_events,
        },
        "trace": trace,
    })
}

fn normalize_redaction_key(key: &str) -> String {
    key.chars()
        .filter(|c| *c != '_' && *c != '-')
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn is_username_bundle_key(norm_key: &str) -> bool {
    matches!(
        norm_key,
        "sshusername" | "osusername" | "username" | "loginuser"
    )
}

fn is_secret_bundle_key(norm_key: &str) -> bool {
    matches!(
        norm_key,
        "currentpassword"
            | "temppassword"
            | "password"
            | "passwd"
            | "passcode"
            | "secret"
            | "secretkey"
            | "clientsecret"
            | "privatekey"
            | "servercert"
            | "clientcert"
            | "cert"
            | "certificate"
            | "transportkey"
            | "apikey"
            | "accesstoken"
            | "refreshtoken"
            | "sessiontoken"
            | "authtoken"
            | "idtoken"
            | "token"
            | "ticket"
            | "leaseid"
            | "permit"
            | "proof"
            | "hmac"
            | "jwt"
            | "xmeshauth"
            | "pairingpin"
            | "invitecode"
            | "authorization"
            | "cookie"
            | "setcookie"
            | "credential"
            | "signature"
    )
}

fn redact_bundle_field_value(key: &str, val: serde_json::Value) -> serde_json::Value {
    let norm = normalize_redaction_key(key);
    match val {
        serde_json::Value::String(s) => {
            if is_username_bundle_key(&norm) {
                let redacted = if s.trim().is_empty() {
                    String::new()
                } else {
                    "<USER>".to_string()
                };
                serde_json::Value::String(redacted)
            } else if is_secret_bundle_key(&norm) {
                let redacted = if s.trim().is_empty() {
                    String::new()
                } else {
                    "<REDACTED>".to_string()
                };
                serde_json::Value::String(redacted)
            } else if matches!(norm.as_str(), "link" | "invitelink") {
                let frag_redacted = match s.split_once('#') {
                    Some((prefix, _)) => format!("{prefix}#<redacted>"),
                    None => s,
                };
                serde_json::Value::String(crate::ai_assist::sanitize_and_truncate_output(
                    &frag_redacted,
                    2048,
                ))
            } else {
                serde_json::Value::String(crate::ai_assist::sanitize_and_truncate_output(&s, 2048))
            }
        }
        other => redact_bundle_json(other),
    }
}

pub(super) fn redact_bundle_json(val: serde_json::Value) -> serde_json::Value {
    match val {
        serde_json::Value::String(s) => {
            serde_json::Value::String(crate::ai_assist::sanitize_and_truncate_output(&s, 2048))
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(redact_bundle_json).collect())
        }
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
                .map(|(k, v)| {
                    let clean_v = redact_bundle_field_value(&k, v);
                    (k, clean_v)
                })
                .collect(),
        ),
        other => other,
    }
}

pub(super) fn locate_local_host_cli(client_exe: &std::path::Path) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = client_exe.parent() {
        candidates.push(dir.join("piulink-host.exe"));
        if let Some(parent) = dir.parent() {
            candidates.push(parent.join("PiuLink Host").join("piulink-host.exe"));
        }
    }
    candidates.push(PathBuf::from(
        r"C:\Program Files\ATIPiu Labs\PiuLink Host\piulink-host.exe",
    ));
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        candidates.push(
            local
                .join("ATIPiu Labs")
                .join("PiuLink Host")
                .join("piulink-host.exe"),
        );
    }
    candidates.into_iter().find(|p| p.is_file())
}

pub(super) fn capture_local_host_summary_json(host_cli: &std::path::Path) -> serde_json::Value {
    use std::io::Read as _;
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = match Command::new(host_cli)
        .args(["summary", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(c) => c,
        Err(err) => {
            return json!({
                "collected": false,
                "error": crate::ai_assist::sanitize_and_truncate_output(&err.to_string(), 256),
            });
        }
    };

    let mut stdout_pipe = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut out) = stdout_pipe {
            let _ = out.take(512 * 1024).read_to_end(&mut buf);
        }
        buf
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return json!({
                    "collected": false,
                    "error": "piulink-host summary --json timed out after 6s",
                });
            }
        }
    }
    let out_bytes = reader.join().unwrap_or_default();
    match serde_json::from_slice::<serde_json::Value>(&out_bytes) {
        Ok(parsed) => json!({
            "collected": true,
            "summary": redact_bundle_json(parsed),
        }),
        Err(err) => json!({
            "collected": false,
            "error": format!("Failed to parse piulink-host summary JSON: {err}"),
        }),
    }
}

pub(crate) fn build_bundle_json(with_host_override: Option<bool>) -> serde_json::Value {
    let exe = exe_path();
    let client_doctor = redact_bundle_json(build_doctor_json());
    let hud_records = hud_log_path()
        .as_deref()
        .map(|p| read_hud_log_file(p, 10).records)
        .unwrap_or_default();
    let trace_scan = client_local_data_dir()
        .map(|b| collect_stream_trace_files(&b.join("logs")))
        .unwrap_or(TraceFilesSummary {
            latest_path: None,
            file_count: 0,
            total_bytes: 0,
            files: Vec::new(),
        });
    let trace_records = trace_scan
        .latest_path
        .as_deref()
        .map(|p| read_hud_log_file(p, 15).records)
        .unwrap_or_default();

    let host_cli = locate_local_host_cli(&exe);
    let include_host = with_host_override.unwrap_or_else(|| host_cli.is_some());
    let local_host = if !include_host {
        json!({ "included": false, "reason": "skipped" })
    } else if let Some(ref cli_path) = host_cli {
        let mut captured = capture_local_host_summary_json(cli_path);
        captured["included"] = json!(true);
        captured
    } else {
        json!({ "included": false, "reason": "piulink-host.exe not installed on this machine" })
    };

    let generated_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    json!({
        "schema": 1,
        "kind": "piulink-offline-diagnostic-bundle",
        "generatedAtUnix": generated_unix,
        "privacyNote": "User paths, tokens/secrets, and public IPv4 addresses are automatically redacted. Review before sharing externally.",
        "client": {
            "doctor": client_doctor,
            "recentHudRecords": redact_bundle_json(json!(hud_records)),
            "recentTraceRecords": redact_bundle_json(json!(trace_records)),
        },
        "localHost": local_host,
    })
}

pub(super) fn bundle_cmd(options: &[&str], json_output: bool) -> Result<(), Error> {
    let mut with_host_override: Option<bool> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut i = 0;
    while i < options.len() {
        match options[i] {
            "--with-local-host" => {
                with_host_override = Some(true);
                i += 1;
            }
            "--no-local-host" => {
                with_host_override = Some(false);
                i += 1;
            }
            "--out" => {
                let Some(val) = options.get(i + 1) else {
                    return Err(Error::Usage("Option --out requires a file path.".into()));
                };
                if val.trim().is_empty() || val.starts_with('-') {
                    return Err(Error::Usage("Option --out requires a valid file path.".into()));
                }
                out_path = Some(PathBuf::from(val));
                i += 2;
            }
            _ => {
                return Err(Error::Usage(
                    "Usage: piulink bundle [--with-local-host|--no-local-host] [--out FILE] [--json]"
                        .into(),
                ));
            }
        }
    }

    let bundle = build_bundle_json(with_host_override);

    if let Some(dest) = out_path {
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| Error::Operation(format!("Could not create output directory: {e}")))?;
        }
        let serialized = serde_json::to_vec_pretty(&bundle)
            .map_err(|e| Error::Operation(format!("Could not serialize bundle: {e}")))?;
        std::fs::write(&dest, &serialized)
            .map_err(|e| Error::Operation(format!("Could not write bundle file: {e}")))?;
        if json_output {
            print_json(&json!({
                "written": dest.display().to_string(),
                "bytes": serialized.len(),
                "localHostIncluded": bundle["localHost"]["included"],
            }))?;
        } else {
            outln(format_args!(
                "Wrote sanitized offline diagnostic bundle ({} bytes) -> {}",
                serialized.len(),
                dest.display()
            ))?;
        }
        Ok(())
    } else {
        let _ = json_output;
        print_json(&bundle)
    }
}
