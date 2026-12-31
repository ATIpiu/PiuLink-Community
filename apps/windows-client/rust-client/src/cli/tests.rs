use super::{
    diagnostics::{confirm_log_upload, filter_error_warn_events, filter_stream_events, parse_diag_flags},
    doctor_bundle::{
        doctor_exit_code, evaluate_doctor_health, locate_local_host_cli, redact_bundle_json,
        DoctorFinding,
    },
    routes::{route_network_priority, select_recommended_route_index, EvaluatedCandidate},
    stream_cmds::{
        fingerprint_matches_expected, format_stream_settings_summary, normalize_fingerprint,
        parse_invite_sanitized, stream_options, validate_persisted_prefs_options,
    },
    telemetry::{
        apply_trace_mode_in_dir, collect_stream_trace_files, is_stream_trace_filename,
        read_hud_log_file, trace_log_report_json_from_dir,
    },
    *,
};
use crate::commands::StreamSettings;
use serde_json::json;
use std::path::PathBuf;
use uuid::Uuid;


#[test]
fn options_preserve_profile_and_apply_ordered_overrides() {
    let mut saved = StreamSettings::default();
    saved.extras.gather_windows = true;
    let (settings, display, privacy, password, password_stdin) = stream_options(
        saved,
        Some("physical".into()),
        &[
            "--bitrate",
            "15000",
            "--auto-bitrate",
            "stable",
            "--privacy",
            "on",
            "--password-stdin",
        ],
    )
    .unwrap();
    assert_eq!(settings.bitrate_kbps, 15000);
    assert!(settings.auto_bitrate && settings.extras.gather_windows && privacy);
    assert_eq!(settings.auto_bitrate_preference, "stable");
    assert_eq!(display.as_deref(), Some("physical"));
    assert!(password.is_none());
    assert!(password_stdin);
    let (_, _, _, pwd, _) =
        stream_options(StreamSettings::default(), None, &["--password", "12345678"]).unwrap();
    assert_eq!(pwd.as_deref().map(String::as_str), Some("12345678"));
    assert!(stream_options(StreamSettings::default(), None, &["--password", ""]).is_err());
    assert!(stream_options(StreamSettings::default(), None, &["--fps", "+30"]).is_err());
}

#[test]
fn protected_input_reads_one_bounded_utf8_line() {
    let pin = read_protected_line(&b"0024\r\ncancel\n"[..], 4)
        .unwrap()
        .unwrap();
    assert_eq!(pin.as_str(), "0024");
    assert!(read_protected_line(&b"00000\n"[..], 4).is_err());
    assert!(read_protected_line(&b""[..], 4).unwrap().is_none());
}

#[test]
fn probe_latency_uses_the_windows_cli_timespan_format() {
    assert_eq!(timespan(Duration::from_micros(35_921)), "00:00:00.0359210");
    assert_eq!(timespan(Duration::from_secs(2)), "00:00:02");
}

#[test]
fn trust_fingerprint_requires_exact_full_sha256() {
    let full = "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF";
    let full_lower_colon = full
        .to_ascii_lowercase()
        .as_bytes()
        .chunks(2)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect::<Vec<_>>()
        .join(":");
    let mut wrong = full.to_owned();
    wrong.replace_range(63..64, "0");

    assert!(fingerprint_matches_expected(full, full));
    assert!(fingerprint_matches_expected(&full_lower_colon, full));
    assert!(!fingerprint_matches_expected(&full[..8], full));
    assert!(!fingerprint_matches_expected(&full[..16], full));
    assert!(!fingerprint_matches_expected(&full[..63], full));
    assert!(!fingerprint_matches_expected(full, &full[..32]));
    assert!(!fingerprint_matches_expected("", full));
    assert!(!fingerprint_matches_expected(&wrong, full));
}

#[test]
fn hud_log_reads_missing_and_valid_jsonl_with_latest_summary() {
    let dir = std::env::temp_dir().join(format!("piulink-hud-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let missing = dir.join("missing.jsonl");
    let absent = read_hud_log_file(&missing, 20);
    assert!(!absent.exists);
    assert!(absent.records.is_empty());
    assert!(absent.latest.is_none());

    let log_file = dir.join("stream-hud.jsonl");
    let content = concat!(
        "{\"ts_ms\":1000,\"width\":1920,\"height\":1080,\"codec\":\"H.264\",\"received_fps\":60.0,\"rendered_fps\":59.8,\"bitrate_mbps\":12.5,\"rtt_ms\":4,\"host_encode_ms\":2.1,\"avg_decode_ms\":1.4,\"queue_render_ms\":0.8}\n",
        "not valid json\n",
        "{\"ts_ms\":2000,\"width\":2560,\"height\":1440,\"codec\":\"HEVC\",\"received_fps\":119.5,\"rendered_fps\":119.2,\"bitrate_mbps\":35.4,\"rtt_ms\":2,\"host_encode_ms\":1.8,\"avg_decode_ms\":1.1,\"queue_render_ms\":0.5}\n"
    );
    std::fs::write(&log_file, content).unwrap();

    let data = read_hud_log_file(&log_file, 20);
    assert!(data.exists);
    assert_eq!(data.records.len(), 2);
    let latest = data.latest.expect("latest summary");
    assert_eq!(latest["width"], 2560);
    assert_eq!(latest["height"], 1440);
    assert_eq!(latest["codec"], "HEVC");
    assert_eq!(latest["received_fps"], 119.5);
    assert_eq!(latest["rendered_fps"], 119.2);
    assert_eq!(latest["bitrate_mbps"], 35.4);
    assert_eq!(latest["rtt_ms"], 2);
    assert_eq!(latest["host_encode_ms"], 1.8);
    assert_eq!(latest["avg_decode_ms"], 1.1);
    assert_eq!(latest["queue_render_ms"], 0.5);

    // Large file (> 128 KiB) exercises the tail-seek reader without reading from byte 0.
    let large_file = dir.join("stream-hud-large.jsonl");
    let mut large = String::with_capacity(180 * 1024);
    for i in 1..=900u64 {
        large.push_str(&format!(
            "{{\"ts_ms\":{},\"width\":2560,\"height\":1440,\"codec\":\"AV1\",\"received_fps\":60.0,\"rendered_fps\":60.0,\"bitrate_mbps\":25.0,\"rtt_ms\":3,\"host_encode_ms\":1.5,\"avg_decode_ms\":0.9,\"queue_render_ms\":0.4,\"pad\":\"{}\"}}\n",
            i * 1000,
            "x".repeat(80)
        ));
    }
    std::fs::write(&large_file, large).unwrap();
    let tail_data = read_hud_log_file(&large_file, 15);
    assert!(tail_data.exists);
    assert_eq!(tail_data.records.len(), 15);
    assert_eq!(tail_data.records.first().unwrap()["ts_ms"], 886_000);
    assert_eq!(tail_data.records.last().unwrap()["ts_ms"], 900_000);
    assert_eq!(tail_data.latest.unwrap()["ts_ms"], 900_000);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn error_warn_event_filter_keeps_only_errors_and_warnings_capped() {
    let mut events = Vec::new();
    for i in 0..30 {
        events.push(json!({ "time": i, "level": "info", "code": "stream.ok" }));
        events.push(json!({ "time": i, "level": if i % 2 == 0 { "error" } else { "warning" }, "code": "connect.failed" }));
    }
    let filtered = filter_error_warn_events(&events, 20);
    assert_eq!(filtered.len(), 20);
    assert_eq!(filtered.first().unwrap()["time"], 10);
    assert_eq!(filtered.last().unwrap()["time"], 29);
}

#[test]
fn collect_stream_trace_files_matches_pid_and_rotated_files() {
    let dir = std::env::temp_dir().join(format!("piulink-trace-scan-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("stream-trace-1234.jsonl"), b"{\"fps\":60}\n").unwrap();
    std::fs::write(dir.join("stream-trace-1234.jsonl.1"), b"{\"fps\":59}\n").unwrap();
    std::fs::write(dir.join("unrelated.log"), b"ignored\n").unwrap();

    let scan = collect_stream_trace_files(&dir);
    assert_eq!(scan.file_count, 2);
    assert_eq!(scan.total_bytes, 22);
    assert!(scan
        .latest_path
        .as_ref()
        .is_some_and(|p| p.file_name().and_then(|n| n.to_str()) == Some("stream-trace-1234.jsonl")));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn redact_bundle_json_scrubs_user_paths_and_public_ips() {
    let raw = json!({
        "path": r"C:\Users\Alice\AppData\Local\ATIPiu Labs\PiuLink Client\logs\stream-hud.jsonl",
        "note": "peer 8.8.8.8 token=supersecret12345 lan 192.168.1.10"
    });
    let clean = redact_bundle_json(raw);
    let path_str = clean["path"].as_str().unwrap();
    let note_str = clean["note"].as_str().unwrap();
    assert!(!path_str.contains("Alice"));
    assert!(path_str.contains("<USER>"));
    assert!(!note_str.contains("8.8.8.8"));
    assert!(!note_str.contains("supersecret12345"));
    assert!(note_str.contains("192.168.1.10"));
}

#[test]
fn redact_bundle_json_scrubs_local_host_invite_link_ssh_username_and_secrets() {
    let live_token = "eyJhbGciOiJFZERTQSJ9.".to_string() + &"X".repeat(222);
    let raw = json!({
        "localHost": {
            "included": true,
            "collected": true,
            "summary": {
                "overallStatus": "healthy",
                "recoveryLogPath": r"C:\Users\15227\AppData\Local\ATIPiu Labs\PiuLink Host\recovery.log",
                "state": {
                    "ready": true,
                    "enabled": true,
                    "link": format!("https://47.93.41.226:8443/piulink/join#{live_token}"),
                    "currentPassword": "host-pin-secret-value",
                    "sshUsername": "15227",
                    "fileInbox": r"C:\Users\15227\Downloads\PiuLink",
                    "addresses": ["192.168.1.8", "47.93.41.226"]
                }
            }
        }
    });
    let clean = redact_bundle_json(raw);
    let state = &clean["localHost"]["summary"]["state"];
    assert_eq!(
        state["link"].as_str(),
        Some("https://47.93.x.x:8443/piulink/join#<redacted>")
    );
    assert_eq!(state["sshUsername"].as_str(), Some("<USER>"));
    assert_eq!(state["currentPassword"].as_str(), Some("<REDACTED>"));
    assert_eq!(
        state["fileInbox"].as_str(),
        Some(r"C:\Users\<USER>\Downloads\PiuLink")
    );
    let serialized = serde_json::to_string(&clean).unwrap();
    assert!(!serialized.contains(&live_token));
    assert!(!serialized.contains("15227"));
    assert!(!serialized.contains("host-pin-secret-value"));
    assert!(!serialized.contains("47.93.41.226"));
    assert!(serialized.contains("192.168.1.8"));
}

#[test]
fn qos_probe_rejects_invalid_target_arguments() {
    assert!(matches!(
        qos_probe_cmd(&["a", "b"], true),
        Err(Error::Usage(_))
    ));
    assert!(matches!(
        qos_probe_cmd(&["-bad"], true),
        Err(Error::Usage(_))
    ));
    assert!(matches!(
        qos_probe_cmd(&["example.com:99999"], true),
        Err(Error::Usage(_))
    ));
}

#[test]
fn doctor_health_findings_and_strict_exit_codes_classify_correctly() {
    // Fresh client with 0 saved hosts and no warnings/errors -> healthy (info finding only), exit 0.
    let (status, findings) = evaluate_doctor_health(0, None, &[]);
    assert_eq!(status, "healthy");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].code, "client.no_saved_hosts");
    assert_eq!(findings[0].severity, "info");
    assert_eq!(doctor_exit_code(status, true), 0);
    assert_eq!(doctor_exit_code(status, false), 0);

    // Elevated HUD metrics -> degraded, strict exit 4, non-strict exit 0.
    let degraded_hud = json!({
        "host_encode_ms": 9.5,
        "avg_decode_ms": 7.2,
        "queue_render_ms": 11.4,
        "rtt_ms": 42
    });
    let (status_deg, findings_deg) = evaluate_doctor_health(2, Some(&degraded_hud), &[]);
    assert_eq!(status_deg, "degraded");
    assert_eq!(findings_deg.len(), 4);
    assert!(findings_deg.iter().all(|f| f.severity == "warning"));
    assert_eq!(doctor_exit_code(status_deg, true), 4);
    assert_eq!(doctor_exit_code(status_deg, false), 0);

    // Error-level connection TLS/rejected event -> unhealthy, strict exit 3, non-strict exit 0.
    let err_events = vec![
        json!({ "level": "error", "code": "connect.tls_rejected" }),
        json!({ "level": "warning", "code": "decode.slow_frame" }),
    ];
    let (status_unhealthy, findings_unhealthy) =
        evaluate_doctor_health(1, None, &err_events);
    assert_eq!(status_unhealthy, "unhealthy");
    assert!(findings_unhealthy
        .iter()
        .any(|f| f.code == "events.connect_auth_or_tls" && f.severity == "error"));
    assert!(findings_unhealthy
        .iter()
        .any(|f| f.code == "events.stream_or_decoder" && f.severity == "warning"));
    assert_eq!(doctor_exit_code(status_unhealthy, true), 3);
    assert_eq!(doctor_exit_code(status_unhealthy, false), 0);
}

#[test]
fn parse_invite_sanitized_validates_and_never_leaks_secret_material() {
    let room_head = "deadbeef";
    let room_tail = "0123456789abcdef0123456789abcdef0123456789abcdef01234567";
    let room = format!("{room_head}{room_tail}");
    assert_eq!(room.len(), 64);
    let host_key = "ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789";
    let access_secret = "9876543210FEDCBA9876543210FEDCBA9876543210FEDCBA9876543210FEDCBA";
    let host_id = "2ada6f80-d8de-4aa3-9dda-6d586923f155";
    let url = format!(
        "https://example.org:8443/piulink/join#{room}.{host_id}.{host_key}.{access_secret}.192.168.1.4:8046~100.105.52.18:8046~[fd00::7]:8046"
    );

    let parsed = parse_invite_sanitized(&url).expect("valid invite");
    assert_eq!(parsed["valid"], true);
    assert_eq!(parsed["serviceBase"], "https://example.org:8443/piulink/");
    assert_eq!(parsed["hostId"], host_id);
    assert_eq!(parsed["roomIdPrefix"], room_head);
    assert_eq!(parsed["hasHostKey"], true);
    assert_eq!(parsed["hasSecret"], true);
    assert_eq!(parsed["portHint"], 8046);
    assert_eq!(parsed["hintCount"], 3);

    let serialized = serde_json::to_string(&parsed).unwrap();
    assert!(
        !serialized.contains(room_tail),
        "remaining 56 chars of bearer room token must never appear in output"
    );
    assert!(
        !serialized.contains(host_key),
        "host_key must never appear in output"
    );
    assert!(
        !serialized.contains(access_secret),
        "access_secret must never appear in output"
    );

    let bad_url = format!("http://example.org/piulink/join#{room}.{host_id}.{host_key}.{access_secret}.");
    let err = parse_invite_sanitized(&bad_url).expect_err("http invite must fail");
    assert!(!err.contains(&room));
    assert!(!err.contains(host_key));
    assert!(!err.contains(access_secret));
}

#[test]
fn route_recommendation_prefers_lowest_latency_direct_and_falls_back_to_invite() {
    let mk = |kind: &'static str,
              net: &'static str,
              addr: Option<&str>,
              active: bool,
              reachable: Option<bool>,
              ms: Option<u64>| EvaluatedCandidate {
        snapshot: devices::routes::RouteCandidateSnapshot {
            id: None,
            label: "route".into(),
            kind,
            network_type: net,
            address: addr.map(str::to_owned),
            active,
            last_used: None,
        },
        probed: reachable.is_some(),
        reachable,
        latency_ms: ms,
        detail: None,
    };

    let cands = vec![
        mk("invite", "invite", None, true, None, None),
        mk("direct", "tailscale", Some("100.100.1.2"), false, Some(true), Some(28)),
        mk("direct", "lan_ipv4", Some("192.168.1.30"), false, Some(true), Some(3)),
    ];
    assert_eq!(
        select_recommended_route_index(&cands, true),
        Some((2, "lowest_latency_reachable_direct"))
    );
    assert_eq!(
        select_recommended_route_index(&cands, false),
        Some((0, "active_saved_route"))
    );

    let all_down = vec![
        mk("direct", "lan_ipv4", Some("192.168.1.30"), true, Some(false), None),
        mk("invite", "invite", None, false, None, None),
    ];
    assert_eq!(
        select_recommended_route_index(&all_down, true),
        Some((1, "direct_unreachable_fallback_to_invite"))
    );

    let p2p_loopback_with_invite = vec![
        mk(
            "invite_cached",
            "p2p_loopback",
            Some("127.152.151.51:47989"),
            false,
            None,
            None,
        ),
        mk("invite", "invite", None, true, None, None),
    ];
    assert_eq!(
        select_recommended_route_index(&p2p_loopback_with_invite, true),
        Some((1, "direct_unreachable_fallback_to_invite"))
    );
    assert!(route_network_priority("lan_ipv4") < route_network_priority("invite"));
    assert!(route_network_priority("invite") < route_network_priority("p2p_loopback"));
}

#[test]
fn persisted_prefs_options_apply_stream_flags_and_reject_ephemeral_flags() {
    let (updated, disp) = validate_persisted_prefs_options(
        StreamSettings::default(),
        None,
        &[
            "--codec",
            "hevc",
            "--hdr",
            "on",
            "--auto-bitrate",
            "quality",
            "--fps",
            "120",
            "--display-id",
            "virtual-1",
        ],
    )
    .unwrap();
    assert_eq!(updated.video_codec, "HEVC");
    assert!(updated.enable_hdr);
    assert!(updated.auto_bitrate);
    assert_eq!(updated.auto_bitrate_preference, "quality");
    assert_eq!(updated.frames_per_second, 120);
    assert_eq!(disp.as_deref(), Some("virtual-1"));
    assert!(crate::stream::validate_stream_settings_for_run(&updated).is_ok());

    for (raw_codec, expected_codec) in [
        ("auto", "auto"),
        ("AUTO", "auto"),
        ("h264", "H.264"),
        ("H.264", "H.264"),
        ("avc", "H.264"),
        ("hevc", "HEVC"),
        ("h265", "HEVC"),
        ("av1", "AV1"),
    ] {
        let (s, _) = validate_persisted_prefs_options(
            StreamSettings::default(),
            None,
            &["--codec", raw_codec, "--display-mode", "WINDOWED", "--audio", "5.1"],
        )
        .unwrap_or_else(|e| panic!("codec {raw_codec} should be accepted: {e}"));
        assert_eq!(s.video_codec, expected_codec);
        assert_eq!(s.display_mode, "windowed");
        assert_eq!(s.audio_configuration, "5.1-surround");
        assert!(crate::stream::validate_stream_settings_for_run(&s).is_ok());
    }

    // Legacy lowercase persisted videoCodec must also pass run_stream validation gracefully.
    let legacy = StreamSettings {
        video_codec: "hevc".into(),
        ..StreamSettings::default()
    };
    let normalized = crate::stream::validate_stream_settings_for_run(&legacy).unwrap();
    assert_eq!(normalized.video_codec, "HEVC");

    assert!(validate_persisted_prefs_options(StreamSettings::default(), None, &[]).is_err());
    assert!(validate_persisted_prefs_options(
        StreamSettings::default(),
        None,
        &["--password", "123456"]
    )
    .is_err());
    assert!(validate_persisted_prefs_options(
        StreamSettings::default(),
        None,
        &["--privacy", "on"]
    )
    .is_err());
}

#[test]
fn trace_log_reads_rotated_file_when_primary_is_empty_or_rotated_is_newer() {
    let dir = std::env::temp_dir().join(format!("piulink-trace-rot-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();

    // Case 1: primary .jsonl is empty (just rotated), .jsonl.1 has records.
    std::fs::write(dir.join("stream-trace-100.jsonl"), b"").unwrap();
    std::fs::write(
        dir.join("stream-trace-100.jsonl.1"),
        b"{\"ts\":1,\"fps\":60}\n{\"ts\":2,\"fps\":59}\n",
    )
    .unwrap();
    let report = trace_log_report_json_from_dir(&dir, 10);
    assert_eq!(report["count"], 2);
    assert!(report["latestPath"]
        .as_str()
        .is_some_and(|p| p.ends_with("stream-trace-100.jsonl.1")));

    // Case 2: primary .jsonl has only 1 record, .jsonl.1 supplies earlier records up to limit.
    std::fs::write(dir.join("stream-trace-100.jsonl"), b"{\"ts\":3,\"fps\":60}\n").unwrap();
    let combined = trace_log_report_json_from_dir(&dir, 10);
    assert_eq!(combined["count"], 3);
    assert_eq!(combined["records"][0]["ts"], 1);
    assert_eq!(combined["records"][2]["ts"], 3);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn trace_off_and_clear_propagate_remove_file_errors() {
    let dir = std::env::temp_dir().join(format!("piulink-trace-err-{}", Uuid::new_v4()));
    let logs_dir = dir.join("logs");
    std::fs::create_dir_all(&logs_dir).unwrap();

    // Missing flag / empty logs succeed idempotently.
    assert!(apply_trace_mode_in_dir(&dir, "off").is_ok());
    assert!(apply_trace_mode_in_dir(&dir, "clear").is_ok());

    // Directory at debug-trace.flag causes remove_file to fail -> must propagate error.
    let flag_dir = dir.join("debug-trace.flag");
    std::fs::create_dir_all(&flag_dir).unwrap();
    assert!(matches!(
        apply_trace_mode_in_dir(&dir, "off"),
        Err(Error::Operation(_))
    ));
    let _ = std::fs::remove_dir(&flag_dir);

    // Exclusively locked trace file on Windows causes remove_file to fail -> must propagate error.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let locked = logs_dir.join("stream-trace-999.jsonl");
        std::fs::write(&locked, b"{\"fps\":60}\n").unwrap();
        let _guard = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&locked)
            .unwrap();
        assert!(matches!(
            apply_trace_mode_in_dir(&dir, "clear"),
            Err(Error::Operation(_))
        ));
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn doctor_report_redacts_paths_and_cli_accepts_leading_json_flag() {
    let cancel = AtomicBool::new(false);
    // Leading `--json` before a subcommand must be accepted cleanly.
    let code = execute(&["--json".into(), "doctor".into()], &cancel).unwrap();
    assert_eq!(code, 0);
    // Bare `--json` with no subcommand must still be rejected as usage error.
    assert!(matches!(
        execute(&["--json".into()], &cancel),
        Err(Error::Usage(_))
    ));

    // `doctor_report_json` must redact the Windows user profile name from local paths.
    let report = doctor_report_json();
    if let Ok(user) = std::env::var("USERNAME") {
        let user_segment = format!(r"\Users\{user}\");
        let serialized = serde_json::to_string(&report).unwrap();
        assert!(
            !serialized.contains(&user_segment),
            "doctor_report_json leaked raw user path segment: {user_segment}"
        );
    }
}

#[test]
fn version_flags_short_and_long_succeed() {
    let cancel = AtomicBool::new(false);
    assert_eq!(execute(&["--version".into()], &cancel).unwrap(), 0);
    assert_eq!(execute(&["-V".into()], &cancel).unwrap(), 0);
    assert_eq!(execute(&["--version".into(), "--json".into()], &cancel).unwrap(), 0);
}
