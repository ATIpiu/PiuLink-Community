use super::diagnostics::{build_joint_diagnostics_payload, sanitize_diag_token};
use super::*;
use crate::models::{ComponentHealth, ComponentState, GpuInfo, HostSnapshot};

#[test]
fn denial_drains_only_bounded_bodies_and_preserves_the_next_byte() {
    for size in [0, MAX_HTTP_BODY_BYTES, 64_000, MAX_CLIPBOARD_BODY_BYTES] {
        let bytes = vec![0; size + 1];
        let mut remaining = bytes.as_slice();
        drain_bounded_body(&mut remaining, size);
        assert_eq!(remaining.len(), 1);
    }
    let mut untouched = &b"upload"[..];
    drain_bounded_body(&mut untouched, MAX_CLIPBOARD_BODY_BYTES + 1);
    assert_eq!(untouched, b"upload");
}

#[test]
fn sanitize_diag_token_enforces_allowlist_and_length() {
    assert_eq!(sanitize_diag_token("  req_01.a-Z  ", "fb"), "req_01.a-Z");
    assert_eq!(
        sanitize_diag_token("id/1?token=secret\r\nX: y", "fb"),
        "id1tokensecretXy"
    );
    assert_eq!(sanitize_diag_token("   ///  ", "unknown"), "unknown");
    let long = "a".repeat(120);
    assert_eq!(sanitize_diag_token(&long, "fb").len(), 64);
}

#[test]
fn build_joint_diagnostics_payload_sanitizes_and_omits_secrets() {
    let snapshot = HostSnapshot {
        checked_at: "2026-01-01T00:00:00Z".to_string(),
        device_name: "SECRET-USER-PC".to_string(),
        windows_version: "windows (x86_64)".to_string(),
        architecture: "x86_64".to_string(),
        gpus: vec![GpuInfo::classify("NVIDIA GeForce RTX 4090")],
        tailscale: ComponentHealth::new("Tailscale", ComponentState::Stopped, "down", None),
        sunshine: ComponentHealth::new(
            "Streaming Engine",
            ComponentState::Ready,
            "running",
            Some("Config: C:\\Users\\secret\\piulink.conf".to_string()),
        ),
        tailscale_ip: Some("100.64.1.2".to_string()),
        sunshine_endpoint: Some(ComponentHealth::new(
            "HTTP Discovery",
            ComponentState::Ready,
            "ok",
            None,
        )),
        firewall: Some(ComponentHealth::new(
            "Firewall",
            ComponentState::Ready,
            "ok",
            None,
        )),
        display: Some(
            ComponentHealth::new(
                "Display",
                ComponentState::NeedsAttention,
                "no display",
                None,
            )
            .with_code("DISPLAY_NOT_READY"),
        ),
        lan_addresses: vec!["192.168.1.55".to_string()],
    };

    let payload = build_joint_diagnostics_payload(
        1700000000,
        "windows-host",
        "corr-1\nBearer secret",
        "win/client",
        "rep 99",
        &snapshot,
    );
    let serialized = payload.to_string();

    assert!(payload["description"]
        .as_str()
        .unwrap()
        .contains("correlation=corr-1Bearersecret"));
    let events = payload["events"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1]["code"], "host.health");
    assert_eq!(events[1]["level"], "warn");
    let detail = events[1]["detail"].as_str().unwrap();
    assert!(detail.contains("engine=ready"));
    assert!(detail.contains("display=needs_attention"));
    assert!(detail.contains("display_code=DISPLAY_NOT_READY"));
    assert!(detail.contains("tailscale=stopped"));
    assert!(detail.contains("gpu_count=1"));
    assert!(detail.contains("gpu_vendors=nvidia"));
    assert!(detail.contains("has_lan=true"));
    assert!(!serialized.contains("SECRET-USER-PC"));
    assert!(!serialized.contains("192.168.1.55"));
    assert!(!serialized.contains("100.64.1.2"));
    assert!(!serialized.contains("C:\\Users\\secret"));
    assert!(!serialized.contains("RTX 4090"));
}

#[test]
fn redact_diag_line_and_receipt_parser_enforce_diagnostics_contract() {
    let raw = r#"ERROR user=C:\Users\Alice\AppData\Local\ATIPiu Labs\PiuLink Host\host.log peer=192.168.1.88:48989 url=https://47.93.41.226:8443/piulink/join#secret token=mySecretTok123 version=0.7.7"#;
    let clean = redact_diag_line(raw);
    assert!(!clean.contains("Alice"), "leaked username: {clean}");
    assert!(!clean.contains("192.168.1.88"), "leaked IP: {clean}");
    assert!(!clean.contains("47.93.41.226"), "leaked URL IP: {clean}");
    assert!(!clean.contains("mySecretTok123"), "leaked token: {clean}");
    assert!(clean.contains("0.7.7"), "version should be preserved: {clean}");
    assert!(clean.chars().count() <= 240);

    assert_eq!(
        parse_diagnostics_receipt("  0123456789ABCDEF0123\n").unwrap(),
        "0123456789abcdef0123"
    );
    assert_eq!(
        parse_diagnostics_receipt(r#"{"receipt":"abcdef0123456789abcd"}"#).unwrap(),
        "abcdef0123456789abcd"
    );
    assert!(parse_diagnostics_receipt("too-short").is_err());
    assert!(parse_diagnostics_receipt("zzzzzzzzzzzzzzzzzzzz").is_err());
}

#[test]
fn redact_diag_description_handles_multibyte_whitespace_after_secret_keys() {
    let input = "token=\u{3000}abc bearer \u{3000}def password:\u{3000}ghi token=realSecret123";
    let clean = redact_diag_description(input);
    assert!(!clean.contains("realSecret123"), "leaked secret: {clean}");
    assert!(clean.contains("token=[redacted]"), "expected redacted token: {clean}");
}

#[test]
fn joint_diagnostics_payload_reports_real_host_version_not_0_1_0() {
    let snapshot = HostSnapshot {
        checked_at: "2026-12-28T00:00:00Z".to_string(),
        device_name: "TEST".to_string(),
        windows_version: "windows".to_string(),
        architecture: "x86_64".to_string(),
        gpus: Vec::new(),
        tailscale: ComponentHealth::new("Tailscale", ComponentState::Stopped, "down", None),
        sunshine: ComponentHealth::new("Streaming Engine", ComponentState::Ready, "ok", None),
        tailscale_ip: None,
        sunshine_endpoint: None,
        firewall: None,
        display: None,
        lan_addresses: Vec::new(),
    };
    let payload = diagnostics::build_joint_diagnostics_payload_with_logs(
        1700000000,
        "windows-host",
        "v0.7.13-rc1",
        "corr123",
        "windows-client",
        "rep123",
        &snapshot,
        Vec::new(),
    );
    assert_eq!(payload["version"], "0.7.13");
    assert_ne!(payload["version"], "0.1.0");
    assert_ne!(env!("CARGO_PKG_VERSION"), "0.1.0");
}

#[test]
fn prepare_selected_output_retries_http_400_and_resolves_canonical_stream_id() {
    use std::sync::{Arc, Mutex};
    let canonical_id = "{11111111-1111-4111-8111-111111111111}";
    let synthetic_id = "{22222222-2222-4222-8222-222222222222}";
    let seen_outputs = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let seen_clone = seen_outputs.clone();

    let mut ctx = CompanionContext::new("HOSTFP");
    ctx.test_prepare_display_lease = Some(Arc::new(move |_req, _fp, _ready, out, _mode, _shared| {
        seen_clone.lock().unwrap().push(out.map(str::to_owned));
        if out == Some(canonical_id) {
            Ok(false)
        } else {
            anyhow::bail!("Stream admin /api/piulink/prepared failed with HTTP 400: selected display is not available for capture")
        }
    }));
    ctx.test_get_stream_state = Some(Arc::new(move || {
        Ok(crate::stream_admin::StreamHostState {
            active_streams: 0,
            active_stream_fingerprints: Vec::new(),
            current_application_id: 0,
            launch_pending: false,
            display_prepared: false,
            busy: false,
            live_video_resize: true,
            live_video_frame_rate: true,
            per_session_capture_output: true,
            live_display_inventory: true,
            displays: vec![crate::stream_admin::StreamAdminDisplay {
                device_id: canonical_id.to_string(),
                display_name: r"\\.\DISPLAY2".to_string(),
                friendly_name: "PiuLink Virtual Display".to_string(),
                is_primary: false,
            }],
        })
    }));

    let joined = display_routes::prepare_selected_output_with_retry(
        &ctx,
        "00000000-0000-4000-8000-000000000001",
        "AABBCC",
        Some(synthetic_id),
        Some(r"\\.\DISPLAY2"),
        2,
        Some("1920x1080x60"),
    )
    .unwrap();
    assert!(!joined);
    let attempts = seen_outputs.lock().unwrap();
    assert_eq!(
        *attempts,
        vec![Some(synthetic_id.to_string()), Some(canonical_id.to_string())]
    );
}
