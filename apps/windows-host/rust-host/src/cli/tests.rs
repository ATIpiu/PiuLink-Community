use super::{
    config_cmds::{
        build_invite_mutation_json, canonical_pref_key, format_invite_mutation_text,
        parse_bool_toggle, redact_invite_link,
    },
    displays::load_driver_install_warnings,
    health::sanitize_wire_state_for_diagnostics,
    logs::{classify_host_log_level, collect_host_log_sources, locate_stream_log_path, read_tail_lines, summarize_stream_log_lines},
    *,
};
use piulink_host_core::companion::{build_host_diagnostics_upload_payload, collect_host_log_tail_events_for_config};
use piulink_host_core::config::{DerivedPorts, HostConfig, DEFAULT_HTTP_PORT};
use piulink_host_core::local_access::WireState;
use piulink_host_core::models::{ComponentState, HostSnapshot};
use std::path::PathBuf;


#[test]
fn read_tail_lines_returns_exact_tail_without_loading_whole_file() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-cli-tail-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("big.log");
    let mut content = String::new();
    for i in 1..=5000 {
        content.push_str(&format!("line-{i:04}: payload padding abcdefghijklmnopqrstuvwxyz\n"));
    }
    std::fs::write(&path, content.as_bytes()).unwrap();
    let tail = read_tail_lines(&path, 5).unwrap();
    assert_eq!(tail.len(), 5);
    assert!(tail[0].starts_with("line-4996:"));
    assert!(tail[4].starts_with("line-5000:"));
    std::fs::write(&path, r"ERROR C:\Users\test-person\host.log token=fake-secret 8.8.4.4").unwrap();
    let safe = read_tail_lines(&path, 1).unwrap();
    assert!(safe[0].contains("ERROR"));
    for private in ["test-person", "fake-secret", "8.8.4.4"] {
        assert!(!safe[0].contains(private));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn logs_rejects_invalid_lines_flag_instead_of_defaulting() {
    let code = run_cli(&[
        "logs".to_string(),
        "--lines".to_string(),
        "not_a_number".to_string(),
    ]);
    assert_eq!(code, 64);
}

#[test]
fn displays_and_stream_log_reject_invalid_lines_flag() {
    assert_eq!(
        run_cli(&[
            "displays".to_string(),
            "--lines".to_string(),
            "0".to_string(),
        ]),
        64
    );
    assert_eq!(
        run_cli(&[
            "stream-log".to_string(),
            "--lines".to_string(),
            "abc".to_string(),
        ]),
        64
    );
}

#[test]
fn summarize_stream_log_lines_extracts_latest_markers_and_diagnostics() {
    let lines: Vec<String> = vec![
        "[2026-12-24 10:00:01] INFO Video encoder selected: nvenc (h265)",
        "[2026-12-24 10:00:01] INFO Video capture route: dxgi-duplication on \\\\.\\DISPLAY1",
        "[2026-12-24 10:00:02] WARN Reopening desktop capture after DXGI_ERROR_ACCESS_LOST",
        "[2026-12-24 10:00:02] INFO Video capture route: dxgi-duplication on \\\\.\\DISPLAY2",
        "[2026-12-24 10:00:03] INFO Video capture mode updated: 1920x1080@60",
        "[2026-12-24 10:00:04] INFO Sent desktop frame 1: 1920x1080",
        "[2026-12-24 10:00:05] INFO Live encoder bitrate ACK 25000 kbps",
        "[2026-12-24 10:00:06] ERROR Failed to acquire next frame",
        "[2026-12-24 10:00:07] WARN High encode latency 28ms",
        "[2026-12-24 10:00:08] Video encoder selected: amf (hevc)",
        "[2026-12-24 10:00:09] Error: encoder reset needed",
        "[2026-12-24 10:00:10] Live encoder bitrate ACK 30000 kbps",
        "[2026-12-24 10:00:11] FAIL pipeline stalled",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    let s = summarize_stream_log_lines(&lines);
    assert_eq!(
        s.last_encoder.as_deref(),
        Some("[2026-12-24 10:00:08] Video encoder selected: amf (hevc)")
    );
    assert_eq!(
        s.last_capture_route.as_deref(),
        Some("[2026-12-24 10:00:02] INFO Video capture route: dxgi-duplication on \\\\.\\DISPLAY2")
    );
    assert_eq!(
        s.last_mode_update.as_deref(),
        Some("[2026-12-24 10:00:04] INFO Sent desktop frame 1: 1920x1080")
    );
    assert_eq!(
        s.last_bitrate_ack.as_deref(),
        Some("[2026-12-24 10:00:10] Live encoder bitrate ACK 30000 kbps")
    );
    assert_eq!(s.errors.len(), 4);
    assert_eq!(s.warnings.len(), 2);
}

#[test]
fn new_stateless_commands_succeed_when_files_and_pipe_are_missing() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-cli-empty-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let data_dir_str = dir.display().to_string();
    let missing_pipe = format!("ATIPiuLabs.PiuLink.Missing.{}", uuid::Uuid::new_v4().simple());

    assert_eq!(
        run_cli(&[
            "displays".to_string(),
            "--data-dir".to_string(),
            data_dir_str.clone(),
            "--json".to_string(),
        ]),
        0
    );
    assert_eq!(
        run_cli(&[
            "stream-log".to_string(),
            "--data-dir".to_string(),
            data_dir_str.clone(),
            "--json".to_string(),
        ]),
        0
    );
    assert_eq!(
        run_cli(&[
            "summary".to_string(),
            "--data-dir".to_string(),
            data_dir_str,
            "--pipe-name".to_string(),
            missing_pipe,
            "--json".to_string(),
        ]),
        0
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn locate_stream_log_path_finds_log_under_explicit_data_dir() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-cli-streamlog-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let logs_dir = dir.join("logs");
    std::fs::create_dir_all(&logs_dir).unwrap();
    let cfg = HostConfig::new(dir.clone());
    assert!(locate_stream_log_path(&cfg, true).is_none());

    let log_path = logs_dir.join("stream-host.log");
    std::fs::write(
        &log_path,
        "Video encoder selected: nvenc\nLive encoder bitrate ACK 20000\n",
    )
    .unwrap();
    assert_eq!(locate_stream_log_path(&cfg, true).as_deref(), Some(log_path.as_path()));

    let code = run_cli(&[
        "stream-log".to_string(),
        "--data-dir".to_string(),
        dir.display().to_string(),
        "--lines".to_string(),
        "10".to_string(),
        "--json".to_string(),
    ]);
    assert_eq!(code, 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn load_driver_install_warnings_reads_persisted_msi_custom_action_errors() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-cli-drvwarn-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = HostConfig::new(dir.clone());
    std::fs::write(
        dir.join("virtual-devices-state.json"),
        r#"{"displayPhase":"failed","displayError":"--msi-install-display: pnputil failed (exit Some(5))","lastError":"--msi-install-display: pnputil failed (exit Some(5))"}"#,
    )
    .unwrap();
    let warnings = load_driver_install_warnings(&cfg, true);
    assert_eq!(
        warnings,
        vec!["--msi-install-display: pnputil failed (exit Some(5))".to_string()]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn logs_source_and_level_filters_cover_prelogin_crash_and_stream_logs() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-cli-logsources-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(dir.join("logs")).unwrap();
    std::fs::write(
        dir.join("logs").join("prelogin-host.log"),
        "INFO prelogin desk ready\nWARN session switched\nERROR desktop token failed\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("service-crash.log"),
        "thread 'main' panicked at capture loop\n",
    )
    .unwrap();

    let cfg = HostConfig::new(dir.clone());
    let all_sources = collect_host_log_sources(&cfg, true, "all");
    let labels: Vec<&str> = all_sources.iter().map(|(l, _)| l.as_str()).collect();
    assert!(labels.contains(&"prelogin-host.log"));
    assert!(labels.contains(&"service-crash.log"));
    assert_eq!(classify_host_log_level("anything", "service-crash.log"), "error");
    assert_eq!(classify_host_log_level("WARN session switched", "prelogin-host.log"), "warn");
    assert_eq!(classify_host_log_level("INFO prelogin desk ready", "prelogin-host.log"), "info");

    assert_eq!(
        run_cli(&[
            "logs".to_string(),
            "--data-dir".to_string(),
            dir.display().to_string(),
            "--source".to_string(),
            "prelogin".to_string(),
            "--level".to_string(),
            "warn".to_string(),
            "--json".to_string(),
        ]),
        0
    );
    assert_eq!(
        run_cli(&[
            "logs".to_string(),
            "--source".to_string(),
            "unknown".to_string(),
        ]),
        64
    );
    assert_eq!(
        run_cli(&["version".to_string(), "--json".to_string()]),
        0
    );

    let _ = std::fs::remove_dir_all(&dir);
}

fn make_healthy_snapshot() -> HostSnapshot {
    use piulink_host_core::models::{ComponentHealth, GpuInfo};
    HostSnapshot {
        checked_at: "2026-12-25T00:00:00Z".to_string(),
        device_name: "TestHost".to_string(),
        windows_version: "windows (x86_64)".to_string(),
        architecture: "x86_64".to_string(),
        gpus: vec![GpuInfo::classify("NVIDIA GeForce RTX 5090")],
        tailscale: ComponentHealth::new("Tailscale", ComponentState::Stopped, "off", None),
        sunshine: ComponentHealth::new(
            "Streaming Engine",
            ComponentState::Ready,
            "Service PiuLinkStreamHost running and verified PiuLink engine on port 48989",
            None,
        ),
        tailscale_ip: None,
        sunshine_endpoint: Some(ComponentHealth::new(
            "HTTP Discovery",
            ComponentState::Ready,
            "TCP 48989 verified (PiuLink /serverinfo OK)",
            None,
        )),
        firewall: Some(
            ComponentHealth::new(
                "Windows Firewall",
                ComponentState::Ready,
                "2 enabled PiuLink inbound rule(s)",
                None,
            )
            .with_code("FIREWALL_OK"),
        ),
        display: Some(ComponentHealth::new(
            "Display",
            ComponentState::Ready,
            "Physical display available",
            None,
        )),
        lan_addresses: vec!["192.168.1.50".to_string()],
    }
}

#[test]
fn health_findings_and_strict_exit_codes_cover_all_deep_failure_modes() {
    use piulink_host_core::models::ComponentHealth;

    let ports = DerivedPorts::from_http(DEFAULT_HTTP_PORT);
    let healthy = make_healthy_snapshot();
    let (status, findings) =
        evaluate_health_findings(&healthy, &ports, &[], None, Some(true), Some(true));
    assert_eq!(status, "healthy");
    assert!(findings.is_empty());
    assert_eq!(strict_health_exit_code(status, true), 0);
    assert_eq!(strict_health_exit_code(status, false), 0);

    // 1. Third-party firewall (Huorong / 360) + driver install warning -> degraded (exit 4)
    let mut degraded = make_healthy_snapshot();
    degraded.firewall = Some(
        ComponentHealth::new(
            "Windows Firewall",
            ComponentState::NeedsAttention,
            "Third-party security/firewall active: 火绒安全",
            Some("Detected 火绒安全. Ensure inbound TCP 48011/48989 and UDP 48998-49000 are allowed.".to_string()),
        )
        .with_code("FIREWALL_THIRD_PARTY_CONTROLLED"),
    );
    let drv_warnings = vec!["--msi-install-display: pnputil failed (exit 5)".to_string()];
    let (status_deg, findings_deg) =
        evaluate_health_findings(&degraded, &ports, &drv_warnings, None, Some(true), Some(true));
    assert_eq!(status_deg, "degraded");
    assert_eq!(strict_health_exit_code(status_deg, true), 4);
    assert_eq!(strict_health_exit_code(status_deg, false), 0);
    assert!(findings_deg.iter().any(|f| {
        f.code == "FIREWALL_THIRD_PARTY_CONTROLLED"
            && f.severity == "warning"
            && f.summary.contains("piulink-stream-host.exe")
            && f.summary.contains("48011")
    }));
    assert!(findings_deg.iter().any(|f| {
        f.code == "DRIVER_INSTALL_WARNING"
            && f.suggested_command == "piulink-host vdev status --json"
    }));

    // 2. Service stopped + endpoint unreachable + display not ready -> unhealthy (exit 3)
    let mut unhealthy = make_healthy_snapshot();
    unhealthy.sunshine = ComponentHealth::new(
        "Streaming Engine",
        ComponentState::Stopped,
        "Windows service PiuLinkStreamHost is Stopped (port 48989 not ready)",
        None,
    );
    unhealthy.sunshine_endpoint = Some(ComponentHealth::new(
        "HTTP Discovery",
        ComponentState::Stopped,
        "TCP 48989 unreachable",
        None,
    ));
    unhealthy.display = Some(
        ComponentHealth::new(
            "Display",
            ComponentState::NeedsAttention,
            "No physical display and no PiuLink virtual display installed",
            None,
        )
        .with_code("DISPLAY_NOT_READY"),
    );
    let (status_unh, findings_unh) =
        evaluate_health_findings(&unhealthy, &ports, &[], Some(&[]), Some(true), Some(true));
    assert_eq!(status_unh, "unhealthy");
    assert_eq!(strict_health_exit_code(status_unh, true), 3);
    assert_eq!(strict_health_exit_code(status_unh, false), 0);
    assert!(findings_unh.iter().any(|f| {
        f.code == "SERVICE_STOPPED"
            && f.suggested_command == "piulink-host service start --json"
    }));
    assert!(findings_unh
        .iter()
        .any(|f| f.code == "ENDPOINT_UNREACHABLE"));
    assert!(findings_unh.iter().any(|f| {
        f.code == "DISPLAY_NOT_READY"
            && f.suggested_command == "piulink-host vdev install-vdd --json"
    }));

    // 3. Running service with worker port not listening + headless VDD installed but disabled
    let mut port_down = make_healthy_snapshot();
    port_down.sunshine = ComponentHealth::new(
        "Streaming Engine",
        ComponentState::Stopped,
        "Windows service PiuLinkStreamHost is Running, but piulink-stream-host.exe is not running (port 48989 not listening)",
        None,
    );
    port_down.display = Some(ComponentHealth::new(
        "Display",
        ComponentState::Ready,
        "PiuLink virtual display installed",
        None,
    ));
    let (status_pd, findings_pd) =
        evaluate_health_findings(&port_down, &ports, &[], Some(&[]), Some(true), Some(true));
    assert_eq!(status_pd, "unhealthy");
    assert!(findings_pd.iter().any(|f| {
        f.code == "PORT_NOT_LISTENING"
            && f.suggested_command == "piulink-host service restart --json"
    }));
    assert!(findings_pd.iter().any(|f| {
        f.code == "DISPLAY_NOT_READY"
            && f.suggested_command == "piulink-host vdev create-vdd --json"
    }));

    // 4. Missing piulink-direct.exe -> unhealthy (exit 3) with DIRECT_TUNNEL_BINARY_MISSING
    let (status_no_direct, findings_no_direct) =
        evaluate_health_findings(&healthy, &ports, &[], None, Some(true), Some(false));
    assert_eq!(status_no_direct, "unhealthy");
    assert_eq!(strict_health_exit_code(status_no_direct, true), 3);
    assert!(findings_no_direct.iter().any(|f| {
        f.code == "DIRECT_TUNNEL_BINARY_MISSING" && f.severity == "error"
    }));

    let (status_none_direct, findings_none_direct) =
        evaluate_health_findings(&healthy, &ports, &[], None, Some(true), None);
    assert_eq!(status_none_direct, "healthy");
    assert!(findings_none_direct.is_empty());
}

#[test]
fn upload_logs_dry_run_is_offline_and_non_tty_without_yes_returns_exit_2() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-cli-upload-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(dir.join("logs")).unwrap();
    std::fs::write(
        dir.join("logs").join("host.log"),
        r#"WARN config=C:\Users\SecretUser\AppData\Local\host.conf peer=192.168.50.99 token=superSecretToken99"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("service-crash.log"),
        "PANIC encoder crash at C:\\Users\\SecretUser\\crash.dmp\n",
    )
    .unwrap();
    let data_dir_str = dir.display().to_string();

    // 1. --dry-run succeeds locally with exit code 0
    let dry_code = run_cli_with_tty(
        &[
            "upload-logs".to_string(),
            "--data-dir".to_string(),
            data_dir_str.clone(),
            "--dry-run".to_string(),
            "--correlate".to_string(),
            "abcdef0123456789abcd".to_string(),
            "--description".to_string(),
            "Black screen on C:\\Users\\SecretUser\\Desktop from 10.0.0.8".to_string(),
            "--json".to_string(),
        ],
        false,
    );
    assert_eq!(dry_code, 0);

    // Verify exact payload structure & scrubbing
    let cfg = HostConfig::new(dir.clone());
    let snap = make_healthy_snapshot();
    let log_events = collect_host_log_tail_events_for_config(&cfg, true, 1_750_000_000);
    let payload = build_host_diagnostics_upload_payload(
        1_750_000_000,
        "windows-host",
        env!("CARGO_PKG_VERSION"),
        Some("abcdef0123456789abcd"),
        Some("Black screen on C:\\Users\\SecretUser\\Desktop from 10.0.0.8"),
        &snap,
        log_events,
    );
    let raw_json = serde_json::to_string(&payload).unwrap();
    assert_eq!(payload["schema"], 1);
    assert_eq!(payload["platform"], "windows-host");
    assert!(payload["description"].as_str().unwrap().chars().count() <= 500);
    assert!(!raw_json.contains("SecretUser"), "leaked username: {raw_json}");
    assert!(!raw_json.contains("192.168.50.99"), "leaked IP: {raw_json}");
    assert!(!raw_json.contains("10.0.0.8"), "leaked desc IP: {raw_json}");
    assert!(!raw_json.contains("superSecretToken99"), "leaked secret: {raw_json}");
    for ev in payload["events"].as_array().unwrap() {
        let code = ev["code"].as_str().unwrap();
        assert!(
            matches!(code, "diag.snapshot" | "host.health" | "host.crash" | "host.log"),
            "unexpected event code: {code}"
        );
    }

    // 2. Non-TTY without --dry-run and without --yes MUST return exit code 2
    let confirm_code = run_cli_with_tty(
        &[
            "upload-logs".to_string(),
            "--data-dir".to_string(),
            data_dir_str,
            "--json".to_string(),
        ],
        false,
    );
    assert_eq!(confirm_code, 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prefs_lease_invite_devices_and_approvals_offline_and_validation() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-cli-mgmt-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let data_str = dir.display().to_string();
    let missing_pipe = format!("ATIPiuLabs.PiuLink.Missing.{}", uuid::Uuid::new_v4().simple());

    // 1. prefs show + set all 8 non-password prefs offline
    assert_eq!(
        run_cli(&[
            "prefs".to_string(),
            "show".to_string(),
            "--data-dir".to_string(),
            data_str.clone(),
            "--pipe-name".to_string(),
            missing_pipe.clone(),
            "--json".to_string(),
        ]),
        0
    );
    for key in [
        "autoStart",
        "silentStart",
        "recoverWindows",
        "sessionGuardian",
        "autoUnlockEnabled",
        "exclusiveDisplay",
        "smartDisplay",
        "staticLowHz",
    ] {
        assert_eq!(
            run_cli(&[
                "prefs".to_string(),
                "set".to_string(),
                key.to_string(),
                "on".to_string(),
                "--data-dir".to_string(),
                data_str.clone(),
                "--pipe-name".to_string(),
                missing_pipe.clone(),
                "--json".to_string(),
            ]),
            0
        );
    }
    // Enabling `public` without a host password must fail closed (exit 1)
    assert_eq!(
        run_cli(&[
            "prefs".to_string(),
            "set".to_string(),
            "public".to_string(),
            "on".to_string(),
            "--data-dir".to_string(),
            data_str.clone(),
            "--pipe-name".to_string(),
            missing_pipe.clone(),
            "--json".to_string(),
        ]),
        1
    );

    // 2. lease status + reset clears leftover display_device.state
    let persistence_file = dir.join("display_device.state");
    std::fs::write(&persistence_file, b"{}").unwrap();
    assert_eq!(
        run_cli(&[
            "lease".to_string(),
            "status".to_string(),
            "--data-dir".to_string(),
            data_str.clone(),
            "--pipe-name".to_string(),
            missing_pipe.clone(),
            "--json".to_string(),
        ]),
        0
    );
    assert_eq!(
        run_cli(&[
            "lease".to_string(),
            "reset".to_string(),
            "--data-dir".to_string(),
            data_str.clone(),
            "--pipe-name".to_string(),
            missing_pipe.clone(),
            "--json".to_string(),
        ]),
        0
    );
    assert!(!persistence_file.exists());

    // 3. invite status redacts secret fragment by default, devices list & approvals status work offline
    assert_eq!(
        redact_invite_link("https://47.93.41.226:8443/piulink/join#secret.fragment"),
        "https://47.93.41.226:8443/piulink/join#<redacted>"
    );
    for sub in ["invite", "devices", "approvals"] {
        assert_eq!(
            run_cli(&[
                sub.to_string(),
                "--data-dir".to_string(),
                data_str.clone(),
                "--pipe-name".to_string(),
                missing_pipe.clone(),
                "--json".to_string(),
            ]),
            0
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn invite_enable_and_rotate_redact_link_unless_reveal_is_set() {
    let link = Some("https://piulink.example/join#supersecret.token.material");

    for action in ["enable", "rotate"] {
        let redacted_json = build_invite_mutation_json(action, true, 2, link, false);
        assert_eq!(redacted_json["linkRedacted"], true);
        assert_eq!(
            redacted_json["link"],
            "https://piulink.example/join#<redacted>"
        );
        let redacted_text = format_invite_mutation_text(action, true, link, false);
        assert!(!redacted_text.contains("supersecret.token.material"));
        assert!(redacted_text.contains("#<redacted>"));

        let revealed_json = build_invite_mutation_json(action, true, 2, link, true);
        assert_eq!(revealed_json["linkRedacted"], false);
        assert_eq!(
            revealed_json["link"],
            "https://piulink.example/join#supersecret.token.material"
        );
        let revealed_text = format_invite_mutation_text(action, true, link, true);
        assert_eq!(
            revealed_text,
            "https://piulink.example/join#supersecret.token.material"
        );
    }
}

#[test]
fn summary_wire_state_redaction_strips_invite_token_and_password() {
    let raw_token = "T".repeat(243);
    let mut state: WireState = serde_json::from_value(serde_json::json!({
        "ready": true,
        "enabled": true,
        "link": format!("https://47.93.41.226:8443/piulink/join#{raw_token}"),
        "invitationPresentations": 3,
        "hasPassword": true,
        "currentPassword": "plaintext-host-password",
        "publicEnabled": true,
        "hostPort": 48989,
        "addresses": ["192.168.1.8"],
        "autoStart": true,
        "silentStart": false,
        "recoverWindows": true,
        "exclusiveDisplay": false,
        "smartDisplay": true,
        "staticLowHz": false,
        "sessionGuardian": true,
        "autoUnlockEnabled": true,
        "vddInstalled": true,
        "vddEnabled": false,
        "vddStatus": "installed",
        "hasPhysicalDisplay": true,
        "displayReady": true,
        "micReady": true,
        "micHasPackage": true,
        "micStatus": "ready",
        "vigembusInstalled": true,
        "tailscaleReady": false,
        "sshRunning": true,
        "sshStatus": "running",
        "sshUsername": "15227",
        "sshPort": 22,
        "streamServiceRunning": true,
        "streamPortListening": true,
        "serviceStopped": false,
        "activeStreamCount": 0,
        "activeStreamFingerprints": [],
        "companionListening": true,
        "fileTransferListening": true,
        "fileInbox": "C:\\Users\\15227\\Downloads\\PiuLink",
        "rendezvousServers": []
    }))
    .expect("valid WireState fixture");

    sanitize_wire_state_for_diagnostics(&mut state);

    assert_eq!(
        state.link.as_deref(),
        Some("https://47.93.41.226:8443/piulink/join#<redacted>")
    );
    assert_eq!(state.current_password.as_deref(), Some("<redacted>"));
    let serialized = serde_json::to_string(&state).unwrap();
    assert!(!serialized.contains(&raw_token));
    assert!(!serialized.contains("plaintext-host-password"));
}

#[test]
fn logs_filters_before_tail_includes_rotated_surfaces_read_errors_and_respects_warn_prefix() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-cli-logs-audit-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let logs_dir = dir.join("logs");
    std::fs::create_dir_all(&logs_dir).unwrap();

    // 1. WARN lines mentioning "failed" or "ERROR" must stay classified as warn, not error.
    assert_eq!(
        classify_host_log_level("WARN: probe failed, retrying", "stream-host.log"),
        "warn"
    );
    assert_eq!(
        classify_host_log_level(
            "[2026-12-25 10:00:02] WARN Reopening desktop capture after DXGI_ERROR_ACCESS_LOST",
            "stream-host.log"
        ),
        "warn"
    );
    assert_eq!(
        classify_host_log_level("2026-12-25T10:00:02Z WARNING: fallback failed", "host.log"),
        "warn"
    );
    assert_eq!(
        classify_host_log_level("ERROR: encoder init failed", "stream-host.log"),
        "error"
    );

    // 2. Rotated stream-host.log.1 and prelogin-host.log.1 are included, and --level filters
    // BEFORE tail truncation (so an error buried before 50 trailing INFO lines is still returned).
    std::fs::write(
        logs_dir.join("stream-host.log.1"),
        "ERROR rotated stream failure\nINFO rotated tail\n",
    )
    .unwrap();
    let mut primary_stream = String::from("ERROR buried stream error\nWARN: transient failed\n");
    for i in 0..50 {
        primary_stream.push_str(&format!("INFO trailing heartbeat {i}\n"));
    }
    std::fs::write(logs_dir.join("stream-host.log"), &primary_stream).unwrap();
    std::fs::write(
        logs_dir.join("prelogin-host.log.1"),
        "ERROR rotated prelogin failure\n",
    )
    .unwrap();

    let cfg = HostConfig::new(dir.clone());
    let entries = build_logs_entries(&cfg, true, "all", "error", 5).unwrap();
    let lines: Vec<&str> = entries
        .iter()
        .filter_map(|e| e.get("line").and_then(|v| v.as_str()))
        .collect();
    let sources: Vec<&str> = entries
        .iter()
        .filter_map(|e| e.get("source").and_then(|v| v.as_str()))
        .collect();
    assert!(lines.contains(&"ERROR buried stream error"), "got: {lines:?}");
    assert!(lines.contains(&"ERROR rotated stream failure"), "got: {lines:?}");
    assert!(lines.contains(&"ERROR rotated prelogin failure"), "got: {lines:?}");
    assert!(
        !lines.iter().any(|l| l.contains("WARN: transient failed")),
        "WARN line must not be misclassified as error: {lines:?}"
    );
    assert!(sources.contains(&"stream-host.log.1"));
    assert!(sources.contains(&"prelogin-host.log.1"));

    // 3. Unreadable log file surfaces an error instead of silently returning empty.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let locked_path = logs_dir.join("stream-host.log");
        let _exclusive = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&locked_path)
            .unwrap();
        let err = build_logs_entries(&cfg, true, "stream", "all", 10)
            .expect_err("exclusive lock must surface read error");
        assert!(err.contains("stream-host.log"), "unexpected error: {err}");
    }

    let _ = std::fs::remove_dir_all(&dir);
}
