use super::*;
use crate::access_authority::DeviceAccessAuthority;
use crate::companion::types::read_os_clipboard_with_checker;
use crate::file_transfer::FileTransferManager;
use crate::tls_identity::HostTlsIdentity;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[test]
fn device_access_owner_approval_never_auto_trusts_without_ui_or_callback() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-approval-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();

    // 1. No callback & no wait timeout -> Declined (never auto-trusts).
    let auth1 = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da1.json")).unwrap(),
    ));
    let ctx1 = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth1.clone())
        .with_tls_identity(&host_id);
    let mut srv1 = DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx1)
        .unwrap();
    let resp1 = send_device_access_tls_proof(
        srv1.local_addr(),
        &client_id,
        &serde_json::json!({ "name": "Test Phone", "requestApproval": true }),
    );
    assert_eq!(resp1["status"], "Declined");
    assert!(resp1["launchPermit"].is_null());
    assert!(auth1.lock().unwrap().devices().is_empty());

    // 1b. Without password and without requestApproval -> requires owner approval (never auto-allows "open").
    let resp_no_pw = send_device_access_tls_proof(
        srv1.local_addr(),
        &client_id,
        &serde_json::json!({ "name": "Unprompted Phone" }),
    );
    assert_eq!(resp_no_pw["status"], "PasswordRequired");
    assert_eq!(resp_no_pw["method"], "approval");
    assert!(resp_no_pw["launchPermit"].is_null());
    assert!(auth1.lock().unwrap().devices().is_empty());
    srv1.stop();

    // 2. Callback returns Deny -> Declined.
    let auth2 = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da2.json")).unwrap(),
    ));
    let ctx2 = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth2.clone())
        .with_tls_identity(&host_id)
        .with_approval_callback(|_, _| ApprovalDecision::Deny);
    let mut srv2 = DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx2)
        .unwrap();
    let resp2 = send_device_access_tls_proof(
        srv2.local_addr(),
        &client_id,
        &serde_json::json!({ "name": "Test Phone", "requestApproval": true }),
    );
    assert_eq!(resp2["status"], "Declined");
    assert!(auth2.lock().unwrap().devices().is_empty());
    srv2.stop();

    // 3. Callback returns AllowOnce -> Authorized with permit, NO persistent trust saved.
    let auth_once = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da-once.json")).unwrap(),
    ));
    let ctx_once = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth_once.clone())
        .with_tls_identity(&host_id)
        .with_approval_callback(|_, _| ApprovalDecision::AllowOnce);
    let mut srv_once =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_once)
            .unwrap();
    let resp_once = send_device_access_tls_proof(
        srv_once.local_addr(),
        &client_id,
        &serde_json::json!({ "name": "Guest Phone", "requestApproval": true }),
    );
    assert_eq!(resp_once["status"], "Authorized");
    assert_eq!(resp_once["method"], "approval");
    assert!(resp_once["launchPermit"].as_str().is_some());
    assert_eq!(auth_once.lock().unwrap().devices().len(), 1);
    assert!(
        !auth_once.lock().unwrap().devices()[0].trusted,
        "AllowOnce must register with trusted=false and not persist permanent trust"
    );
    srv_once.stop();

    // 4. Callback returns Trust without password -> Authorized, but trusted=false (no auto-trust without password).
    let auth3 = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da3.json")).unwrap(),
    ));
    let ctx3 = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth3.clone())
        .with_tls_identity(&host_id)
        .with_approval_callback(|name, _| {
            if name == "Test Phone" {
                ApprovalDecision::Trust
            } else {
                ApprovalDecision::Deny
            }
        });
    let mut srv3 = DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx3)
        .unwrap();
    let resp3 = send_device_access_tls_proof(
        srv3.local_addr(),
        &client_id,
        &serde_json::json!({ "name": "Test Phone", "requestApproval": true }),
    );
    assert_eq!(resp3["status"], "Authorized");
    assert_eq!(resp3["method"], "approval");
    assert!(resp3["launchPermit"].as_str().is_some());
    assert_eq!(auth3.lock().unwrap().devices().len(), 1);
    assert!(
        !auth3.lock().unwrap().devices()[0].trusted,
        "Must not persist trusted=true when no host password is set"
    );
    srv3.stop();

    // 5. Approval wait has no timeout: slow owner click still succeeds (AllowOnce).
    let auth_slow = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da-slow.json")).unwrap(),
    ));
    let ctx_slow = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth_slow.clone())
        .with_tls_identity(&host_id)
        .with_approval_wait_timeout(Duration::from_millis(40))
        .with_approval_callback(|_, _| {
            std::thread::sleep(Duration::from_millis(90));
            ApprovalDecision::AllowOnce
        });
    let mut srv_slow =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_slow)
            .unwrap();
    let resp_slow = send_device_access_tls_proof(
        srv_slow.local_addr(),
        &client_id,
        &serde_json::json!({ "name": "Slow Phone", "requestApproval": true }),
    );
    assert_eq!(resp_slow["status"], "Authorized");
    assert!(resp_slow["launchPermit"].as_str().is_some());
    assert_eq!(auth_slow.lock().unwrap().devices().len(), 1);
    assert!(
        !auth_slow.lock().unwrap().devices()[0].trusted,
        "AllowOnce must register with trusted=false and not persist permanent trust"
    );
    srv_slow.stop();

    // 6. IPC polling approval allows once (trusted = false), and password verification
    // concurrently cancels any pending approval for the same peer.
    let mut auth_ipc_inner =
        DeviceAccessAuthority::open(dir.join("da-ipc.json")).unwrap();
    auth_ipc_inner.set_password(None, "SecretPass123").unwrap();
    let auth_ipc = Arc::new(Mutex::new(auth_ipc_inner));
    let ctx_ipc = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth_ipc.clone())
        .with_tls_identity(&host_id)
        .with_approval_wait_timeout(Duration::from_secs(1));
    let mut srv_ipc =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_ipc)
            .unwrap();
    let ipc_addr = srv_ipc.local_addr();
    let auth_ipc_approver = auth_ipc.clone();
    let approver = std::thread::spawn(move || {
        for _ in 0..40 {
            let pending = auth_ipc_approver.lock().unwrap().pending_approval();
            if let Some(req) = pending {
                assert!(auth_ipc_approver.lock().unwrap().approve(req.id));
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("timed out waiting for pending approval");
    });
    let resp_ipc = send_device_access_tls_proof(
        ipc_addr,
        &client_id,
        &serde_json::json!({ "name": "IPC Phone", "requestApproval": true }),
    );
    approver.join().unwrap();
    assert_eq!(resp_ipc["status"], "Authorized");
    assert_eq!(auth_ipc.lock().unwrap().devices().len(), 1);
    assert!(
        !auth_ipc.lock().unwrap().devices()[0].trusted,
        "IPC approval must register with trusted=false"
    );

    // Now start a pending approval and concurrently authenticate with password -> pending approval dismissed!
    let client_id2 = Arc::new(HostTlsIdentity::generate().unwrap());
    let client_id2_clone = client_id2.clone();
    let wait_handle = std::thread::spawn(move || {
        send_device_access_tls_proof(
            ipc_addr,
            &client_id2_clone,
            &serde_json::json!({ "name": "Concurrent Phone", "requestApproval": true }),
        )
    });
    let mut saw_pending = false;
    for _ in 0..40 {
        if auth_ipc.lock().unwrap().pending_approval().is_some() {
            saw_pending = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(saw_pending, "expected pending approval to be registered");
    let resp_pw = send_device_access_tls_proof(
        ipc_addr,
        &client_id2,
        &serde_json::json!({ "name": "Concurrent Phone", "password": "SecretPass123" }),
    );
    assert_eq!(resp_pw["status"], "Authorized");
    assert_eq!(resp_pw["method"], "password");
    assert!(
        auth_ipc.lock().unwrap().pending_approval().is_none(),
        "successful password verification must clear pending approval for the same peer"
    );
    assert!(
        !auth_ipc
            .lock()
            .unwrap()
            .devices()
            .iter()
            .find(|d| d.fingerprint == client_id2.fingerprint_sha256_upper)
            .expect("password-authorized device should be registered")
            .trusted,
        "password verification must NOT auto-grant permanent trust"
    );
    let resp_wait = wait_handle.join().unwrap();
    assert_eq!(resp_wait["status"], "Declined");
    srv_ipc.stop();

    // 7. A removed device whose cert still exists in state.json must NOT be resurrected
    // or auto-trusted on reconnect (neither on Marker 0x01 nor on mTLS HTTP).
    let state_json_path = dir.join("state.json");
    std::fs::write(
        &state_json_path,
        serde_json::to_vec_pretty(&serde_json::json!({
            "root": {
                "uniqueid": "11111111-2222-3333-4444-555555555555",
                "named_devices": [{
                    "uuid": "legacy-dev",
                    "name": "Stale Android",
                    "cert": client_id.cert_pem
                }]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let mut auth_stale_inner =
        DeviceAccessAuthority::open(dir.join("da-stale.json")).unwrap();
    auth_stale_inner.set_password(None, "SecretPass123").unwrap();
    let auth_stale = Arc::new(Mutex::new(auth_stale_inner));
    let ctx_stale = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth_stale.clone())
        .with_paired_state_path(state_json_path)
        .with_tls_identity(&host_id);
    let mut srv_stale = DisplayCompanionServer::start_with_context(
        "127.0.0.1:0".parse().unwrap(),
        ctx_stale,
    )
    .unwrap();
    let resp_stale = send_device_access_tls_proof(
        srv_stale.local_addr(),
        &client_id,
        &serde_json::json!({ "name": "Stale Android" }),
    );
    assert_eq!(resp_stale["status"], "PasswordRequired");
    assert!(
        auth_stale.lock().unwrap().devices().is_empty(),
        "removed device must not be resurrected from state.json"
    );
    srv_stale.stop();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn detect_preexisting_virtual_display_checks_all_sources() {
    let physical = CompanionDisplay {
        capture_index: 0,
        device_id: "DISP1".to_string(),
        windows_name: r"\\.\DISPLAY1".to_string(),
        session_output_key: None,
        bounds: None,
        name: "Main Monitor".to_string(),
        width: 1920,
        height: 1080,
        refresh_rate: 60,
        is_primary: true,
        is_virtual: false,
        scale_percent: None,
        scale_options: Vec::new(),
        modes: Vec::new(),
        is_selected: true,
    };
    let virtual_disp = CompanionDisplay {
        capture_index: 1,
        device_id: MANAGED_VIRTUAL_DISPLAY_ID.to_string(),
        windows_name: r"\\.\DISPLAY2".to_string(),
        session_output_key: None,
        bounds: None,
        name: "Virtual Display Driver".to_string(),
        width: 1920,
        height: 1080,
        refresh_rate: 60,
        is_primary: false,
        is_virtual: true,
        scale_percent: None,
        scale_options: Vec::new(),
        modes: Vec::new(),
        is_selected: false,
    };
    assert!(!detect_preexisting_virtual_display(
        false,
        std::slice::from_ref(&physical),
        false,
        false
    ));
    assert!(detect_preexisting_virtual_display(
        true,
        std::slice::from_ref(&physical),
        false,
        false
    ));
    assert!(detect_preexisting_virtual_display(
        false,
        &[physical.clone(), virtual_disp],
        false,
        false
    ));
    assert!(detect_preexisting_virtual_display(
        false,
        std::slice::from_ref(&physical),
        true,
        false
    ));
    // Idle-enabled MttVDD PnP driver with no attached virtual display must NOT
    // be treated as a preexisting virtual monitor.
    assert!(!detect_preexisting_virtual_display(
        false,
        std::slice::from_ref(&physical),
        false,
        true
    ));
}

#[test]
fn device_access_register_failure_returns_failure_instead_of_authorized() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-regfail-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    // Device name > 80 UTF-16 code units causes `register_device` to fail.
    let invalid_name = "A".repeat(81);

    // 1. Approval path returns failure (Unavailable) when register_device fails.
    let auth_approval = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da-approval.json")).unwrap(),
    ));
    let ctx_approval = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth_approval.clone())
        .with_tls_identity(&host_id)
        .with_approval_callback(|_, _| ApprovalDecision::Trust);
    let mut srv_approval = DisplayCompanionServer::start_with_context(
        "127.0.0.1:0".parse().unwrap(),
        ctx_approval,
    )
    .unwrap();
    let resp_approval = send_device_access_tls_proof(
        srv_approval.local_addr(),
        &client_id,
        &serde_json::json!({ "name": invalid_name, "requestApproval": true }),
    );
    assert_eq!(resp_approval["status"], "Unavailable");
    assert_eq!(resp_approval["method"], "approval");
    assert!(resp_approval["launchPermit"].is_null());
    assert!(auth_approval.lock().unwrap().devices().is_empty());
    srv_approval.stop();

    // 2. Password path returns failure (Unavailable) when register_device fails.
    let mut auth_pw_inner =
        DeviceAccessAuthority::open(dir.join("da-password.json")).unwrap();
    auth_pw_inner.set_password(None, "secret-pass-123").unwrap();
    let auth_pw = Arc::new(Mutex::new(auth_pw_inner));
    let ctx_pw = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth_pw.clone())
        .with_tls_identity(&host_id);
    let mut srv_pw =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_pw)
            .unwrap();
    let resp_pw = send_device_access_tls_proof(
        srv_pw.local_addr(),
        &client_id,
        &serde_json::json!({ "name": invalid_name, "password": "secret-pass-123" }),
    );
    assert_eq!(resp_pw["status"], "Unavailable");
    assert_eq!(resp_pw["method"], "password");
    assert!(resp_pw["launchPermit"].is_null());
    assert!(auth_pw.lock().unwrap().devices().is_empty());
    srv_pw.stop();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clipboard_snapshot_round_trip_monotonic_sequence_and_write_error_propagation() {
    let (dir, client_id, _, mut server) = start_paired_test_server();
    let addr = server.local_addr();
    let req_id = "55555555-5555-4555-8555-555555555555";

    // 1. Initial GET returns structured snapshot with sequence 1.
    let (st, initial) = send_mtls_http(addr, &client_id, "GET", "/v1/displays/clipboard", None);
    assert_eq!(st, 200);
    assert_eq!(initial["sequence"], 1);
    assert!(initial["text"].is_null());
    assert_eq!(initial["applied"], false);
    assert_eq!(initial["available"], true);
    assert_eq!(initial["accepted"], true);
    assert!(initial["updatedAt"].as_str().is_some_and(|s| !s.is_empty()));

    // 2. Matching POST writes clipboard, bumps sequence to 2, sets applied=true and text=null.
    let (st, pushed) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/clipboard",
        Some(&serde_json::json!({
            "sessionId": req_id,
            "sequence": 1,
            "text": "hello-piulink"
        })),
    );
    assert_eq!(st, 200);
    assert_eq!(pushed["sequence"], 2);
    assert_eq!(pushed["applied"], true);
    assert!(pushed["text"].is_null());
    assert_eq!(pushed["available"], true);
    assert_eq!(pushed["accepted"], true);

    // 3. Stale sequence POST does not overwrite and returns current host text with applied=false.
    let (st, conflict) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/clipboard",
        Some(&serde_json::json!({
            "sessionId": req_id,
            "sequence": 1,
            "text": "stale-overwrite"
        })),
    );
    assert_eq!(st, 200);
    assert_eq!(conflict["sequence"], 2);
    assert_eq!(conflict["applied"], false);
    assert_eq!(conflict["text"], "hello-piulink");

    // 4. Subsequent GET returns persisted text and monotonic sequence 2.
    let (st, readback) =
        send_mtls_http(addr, &client_id, "GET", "/v1/displays/clipboard", None);
    assert_eq!(st, 200);
    assert_eq!(readback["sequence"], 2);
    assert_eq!(readback["text"], "hello-piulink");
    assert_eq!(readback["applied"], false);

    server.stop();

    // 5. Write error propagates as HTTP 503 instead of silently returning 200 accepted.
    let host_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da-clip-err.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "ClipClient", true)
        .unwrap();
    let ctx_err = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth)
        .with_tls_identity(&host_id)
        .with_clipboard_writer(|_| anyhow::bail!("clipboard locked by another app"));
    let mut srv_err =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_err)
            .unwrap();
    let (st, err_body) = send_mtls_http(
        srv_err.local_addr(),
        &client_id,
        "POST",
        "/v1/displays/clipboard",
        Some(&serde_json::json!({
            "sessionId": req_id,
            "sequence": 1,
            "text": "fail-write"
        })),
    );
    assert_eq!(st, 503);
    assert_eq!(err_body["error"], "clipboard_unavailable");
    assert_eq!(err_body["applied"], false);
    assert_eq!(err_body["accepted"], false);
    srv_err.stop();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn microphone_capability_get_post_and_input_status_return_structured_json() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-mic-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da-mic.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "MicClient", true)
        .unwrap();
    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id)
        .with_microphone_backends(vec!["wasapi".to_string(), "usbip".to_string()]);
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
            .unwrap();
    let addr = server.local_addr();

    let (st, get_cap) =
        send_mtls_http(addr, &client_id, "GET", "/v1/displays/microphone", None);
    assert_eq!(st, 200);
    assert_eq!(get_cap["supported"], true);
    assert_eq!(get_cap["active"], false);
    assert_eq!(get_cap["backends"], serde_json::json!(["wasapi", "usbip"]));
    assert_eq!(get_cap["selectedBackend"], "wasapi");
    assert_eq!(get_cap["accepted"], true);

    let (st, post_cap) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/microphone",
        Some(&serde_json::json!({ "selectedBackend": "usbip" })),
    );
    assert_eq!(st, 200);
    assert_eq!(post_cap["supported"], true);
    assert_eq!(post_cap["selectedBackend"], "usbip");
    assert_eq!(post_cap["accepted"], true);

    let (st, bad_cap) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/microphone",
        Some(&serde_json::json!({ "selectedBackend": "invalid-backend" })),
    );
    assert_eq!(st, 400);
    assert_eq!(bad_cap["error"], "unsupported_microphone_backend");

    let (st, probe) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/input-status",
        Some(&serde_json::json!({
            "sessionId": "66666666-6666-4666-8666-666666666666",
            "action": "virtualMicrophoneUse",
            "capabilitiesOnly": true
        })),
    );
    assert_eq!(st, 200);
    assert_eq!(probe["supported"], true);
    assert_eq!(probe["active"], false);
    assert_eq!(probe["backends"], serde_json::json!(["wasapi", "usbip"]));
    assert_eq!(probe["selectedBackend"], "usbip");

    server.stop();

    // Verify capabilitiesOnly=false queries the live in-use probe instead of returning false.
    let ctx_active = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth)
        .with_tls_identity(&host_id)
        .with_microphone_backends(vec!["wasapi".to_string()])
        .with_microphone_in_use_probe(|| true);
    let mut server_active =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_active)
            .unwrap();
    let (st, live_probe) = send_mtls_http(
        server_active.local_addr(),
        &client_id,
        "POST",
        "/v1/displays/input-status",
        Some(&serde_json::json!({
            "sessionId": "66666666-6666-4666-8666-666666666666",
            "action": "virtualMicrophoneUse"
        })),
    );
    assert_eq!(st, 200);
    assert_eq!(live_probe["supported"], true);
    assert_eq!(live_probe["active"], true);
    let (st, caps_only) = send_mtls_http(
        server_active.local_addr(),
        &client_id,
        "POST",
        "/v1/displays/input-status",
        Some(&serde_json::json!({
            "sessionId": "66666666-6666-4666-8666-666666666666",
            "action": "virtualMicrophoneUse",
            "capabilitiesOnly": true
        })),
    );
    assert_eq!(st, 200);
    assert_eq!(caps_only["active"], false);
    server_active.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn input_status_text_focus_probe_returns_active_boolean() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-textfocus-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da-textfocus.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "TextFocusClient", true)
        .unwrap();
    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id)
        .with_text_focus_probe(|| true);
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
            .unwrap();
    let (st, probe) = send_mtls_http(
        server.local_addr(),
        &client_id,
        "POST",
        "/v1/displays/input-status",
        Some(&serde_json::json!({
            "sessionId": "66666666-6666-4666-8666-666666666666",
            "action": "textFocus"
        })),
    );
    assert_eq!(st, 200);
    assert_eq!(probe["active"], true);
    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn file_transfer_pair_response_includes_transport_and_client_fields() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-ft-pair-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da-ft.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "TransferClient", true)
        .unwrap();
    let ft = FileTransferManager::new(dir.join("file-transfer.json"), dir.join("staging"));
    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id)
        .with_file_transfer(ft);
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
            .unwrap();

    let (st, resp) = send_mtls_http(
        server.local_addr(),
        &client_id,
        "POST",
        "/v1/transfer/pair",
        Some(&serde_json::json!({
            "deviceId": "windows-0123456789abcdef",
            "deviceName": "Test Desktop",
            "transport": "tls-v2",
            "receiverPort": 48013
        })),
    );
    assert_eq!(st, 200);
    assert_eq!(resp["status"], "ready");
    assert_eq!(resp["transport"], "tls-v2");
    assert_eq!(resp["protocol"], "tls-v2");
    assert_eq!(resp["tls"], true);
    assert_eq!(resp["port"], crate::config::FILE_TRANSFER_PORT);
    assert_eq!(resp["receiverPort"], 48013);
    assert_eq!(resp["directoryV1"], true);
    assert_eq!(resp["paired"], true);
    assert_eq!(
        resp["hostFingerprint"],
        host_id.spki_fingerprint_sha256_upper
    );
    let token = resp["token"].as_str().expect("token string");
    assert!((32..=128).contains(&token.len()));

    // Send-only pair omitting receiverPort must preserve previously registered 48013.
    let (st2, resp2) = send_mtls_http(
        server.local_addr(),
        &client_id,
        "POST",
        "/v1/transfer/pair",
        Some(&serde_json::json!({
            "deviceId": "windows-0123456789abcdef",
            "deviceName": "Test Desktop",
            "transport": "tls-v2"
        })),
    );
    assert_eq!(st2, 200);
    assert_eq!(resp2["status"], "ready");
    assert_eq!(resp2["directoryV1"], true);
    assert_eq!(resp2["receiverPort"], 48013);
    let peers = FileTransferManager::new(dir.join("file-transfer.json"), dir.join("staging"))
        .list_peers()
        .unwrap();
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].port, 48013);

    server.stop();

    // Persistence failure during peer registration must return 503 pairing_failed, never "ready".
    let bad_cfg_dir = dir.join("unwritable-config-dir");
    std::fs::create_dir_all(&bad_cfg_dir).unwrap();
    let ft_bad = FileTransferManager::new(bad_cfg_dir, dir.join("staging-bad"));
    let auth_bad = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da-ft-bad.json")).unwrap(),
    ));
    auth_bad
        .lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "TransferClient", true)
        .unwrap();
    let ctx_bad = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth_bad)
        .with_tls_identity(&host_id)
        .with_file_transfer(ft_bad);
    let mut srv_bad =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_bad)
            .unwrap();
    let (st_err, err_resp) = send_mtls_http(
        srv_bad.local_addr(),
        &client_id,
        "POST",
        "/v1/transfer/pair",
        Some(&serde_json::json!({
            "deviceId": "windows-0123456789abcdef",
            "deviceName": "Test Desktop",
            "transport": "tls-v2",
            "receiverPort": 48013
        })),
    );
    assert_eq!(st_err, 503);
    assert_eq!(err_resp["error"], "pairing_failed");
    assert_ne!(err_resp["status"], "ready");
    srv_bad.stop();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clipboard_privacy_blocked_reads_do_not_leak_sensitive_text() {
    // 1. Unit check: lock-free privacy checker short-circuits before OS clipboard read.
    let reader_called = Arc::new(AtomicBool::new(false));
    let called_clone = reader_called.clone();
    let outcome = read_os_clipboard_with_checker(
        || true,
        move || {
            called_clone.store(true, Ordering::SeqCst);
            Ok(Some("super-secret-password".to_string()))
        },
    )
    .unwrap();
    assert_eq!(outcome, ClipboardReadOutcome::PrivacyBlocked);
    assert!(!reader_called.load(Ordering::SeqCst));

    // 2. Endpoint check: GET/POST /v1/displays/clipboard returns text=null, privacyBlocked=true
    //    and never leaks sensitive text into ClipboardSnapshotState.
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-clip-priv-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da-clip-priv.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "ClipPrivClient", true)
        .unwrap();

    let blocked = Arc::new(AtomicBool::new(true));
    let blocked_for_reader = blocked.clone();
    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id)
        .with_clipboard_reader(move || {
            if blocked_for_reader.load(Ordering::SeqCst) {
                Ok(ClipboardReadOutcome::PrivacyBlocked)
            } else {
                Ok(ClipboardReadOutcome::Text(Some("public-note".to_string())))
            }
        });
    let clip_state_ref = ctx.clipboard_state.clone();
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
            .unwrap();
    let addr = server.local_addr();

    let (st, resp) = send_mtls_http(addr, &client_id, "GET", "/v1/displays/clipboard", None);
    assert_eq!(st, 200);
    assert!(resp["text"].is_null());
    assert_eq!(resp["privacyBlocked"], true);
    assert_eq!(resp["available"], true);
    assert!(clip_state_ref.lock().unwrap().text.is_none());

    // Once privacy marker clears, normal text sync resumes.
    blocked.store(false, Ordering::SeqCst);
    let (st2, resp2) = send_mtls_http(addr, &client_id, "GET", "/v1/displays/clipboard", None);
    assert_eq!(st2, 200);
    assert_eq!(resp2["text"], "public-note");
    assert_eq!(resp2["privacyBlocked"], false);
    assert_eq!(resp2["sequence"], 2);

    // If privacy marker returns later, cached text is still withheld with text=null, privacyBlocked=true.
    blocked.store(true, Ordering::SeqCst);
    let (st3, resp3) = send_mtls_http(addr, &client_id, "GET", "/v1/displays/clipboard", None);
    assert_eq!(st3, 200);
    assert!(resp3["text"].is_null());
    assert_eq!(resp3["privacyBlocked"], true);

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_disable_physical_secondary_monitor_disables_only_target_and_refuses_last() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-disable-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da-disp-dis.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "AndroidClient", true)
        .unwrap();

    let key1 = capture_key_hex(r"\\.\DISPLAY1");
    let key2 = capture_key_hex(r"\\.\DISPLAY2");
    let displays_state = Arc::new(Mutex::new(vec![
        CompanionDisplay {
            capture_index: 0,
            device_id: "phys-1".to_string(),
            name: "Primary Monitor".to_string(),
            windows_name: r"\\.\DISPLAY1".to_string(),
            session_output_key: Some(key1.clone()),
            bounds: Some(CompanionBounds {
                x: 0,
                y: 0,
                width: 2560,
                height: 1440,
            }),
            width: 2560,
            height: 1440,
            refresh_rate: 144,
            is_primary: true,
            is_virtual: false,
            is_selected: true,
            scale_percent: Some(100),
            scale_options: vec![100, 125, 150],
            modes: Vec::new(),
        },
        CompanionDisplay {
            capture_index: 1,
            device_id: "phys-2".to_string(),
            name: "Secondary Monitor".to_string(),
            windows_name: r"\\.\DISPLAY2".to_string(),
            session_output_key: Some(key2.clone()),
            bounds: Some(CompanionBounds {
                x: 2560,
                y: 0,
                width: 1920,
                height: 1080,
            }),
            width: 1920,
            height: 1080,
            refresh_rate: 60,
            is_primary: false,
            is_virtual: false,
            is_selected: false,
            scale_percent: Some(100),
            scale_options: vec![100, 125, 150],
            modes: Vec::new(),
        },
    ]));
    let disabled_targets: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    let enum_state = displays_state.clone();
    let dis_state = displays_state.clone();
    let dis_log = disabled_targets.clone();

    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id)
        .with_display_enumerator(move || enum_state.lock().unwrap().clone())
        .with_display_disabler(move |win_name| {
            dis_log.lock().unwrap().push(win_name.to_string());
            let mut guard = dis_state.lock().unwrap();
            let remaining = crate::display_topology::plan_disable_display(
                guard.clone(),
                win_name,
                |d| d.windows_name.clone(),
            )?;
            *guard = remaining;
            Ok(true)
        });
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
            .unwrap();
    let addr = server.local_addr();
    let sid = "77777777-7777-4777-8777-777777777777";

    // 1. Disabling unknown key returns 409 output_unavailable without touching any monitor.
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "disable",
            "key": "f".repeat(64)
        })),
    );
    assert_eq!(st, 409);
    assert_eq!(j["error"], "output_unavailable");
    assert!(disabled_targets.lock().unwrap().is_empty());

    // 2. Disabling secondary physical monitor disables ONLY \\.\DISPLAY2 and keeps \\.\DISPLAY1 active.
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "disable",
            "key": key2
        })),
    );
    assert_eq!(st, 200, "{j}");
    assert_eq!(*disabled_targets.lock().unwrap(), vec![r"\\.\DISPLAY2".to_string()]);
    let outputs = j["outputs"].as_array().expect("outputs array");
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0]["key"], key1);
    assert_eq!(outputs[0]["name"], "Primary Monitor");

    // 3. Attempting to disable the last remaining active monitor must be refused with 409 output_protected.
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "disable",
            "key": key1
        })),
    );
    assert_eq!(st, 409);
    assert_eq!(j["error"], "output_protected");
    assert_eq!(disabled_targets.lock().unwrap().len(), 1);

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

fn make_test_physical_display(
    capture_index: u32,
    device_id: &str,
    name: &str,
    windows_name: &str,
    x: i32,
    is_primary: bool,
) -> CompanionDisplay {
    CompanionDisplay {
        capture_index,
        device_id: device_id.to_string(),
        name: name.to_string(),
        windows_name: windows_name.to_string(),
        session_output_key: Some(capture_key_hex(windows_name)),
        bounds: Some(CompanionBounds {
            x,
            y: 0,
            width: 1920,
            height: 1080,
        }),
        width: 1920,
        height: 1080,
        refresh_rate: 60,
        is_primary,
        is_virtual: false,
        is_selected: is_primary,
        scale_percent: Some(100),
        scale_options: vec![100, 125, 150],
        modes: Vec::new(),
    }
}

#[test]
fn session_three_monitor_disable_one_then_enable_exclusive_succeeds() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-b151-3mon-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "AndroidClient", true)
        .unwrap();

    let recovery = crate::recovery::DisplayRecoveryJournal::new(dir.join("recovery.json"));
    let key1 = capture_key_hex(r"\\.\DISPLAY1");
    let key3 = capture_key_hex(r"\\.\DISPLAY3");
    let displays_state = Arc::new(Mutex::new(vec![
        make_test_physical_display(0, "phys-1", "Monitor 1", r"\\.\DISPLAY1", 0, true),
        make_test_physical_display(1, "phys-2", "Monitor 2", r"\\.\DISPLAY2", 1920, false),
        make_test_physical_display(2, "phys-3", "Monitor 3", r"\\.\DISPLAY3", 3840, false),
    ]));
    let activated_targets: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    let enum_state = displays_state.clone();
    let dis_state = displays_state.clone();
    let act_state = displays_state.clone();
    let act_log = activated_targets.clone();

    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id)
        .with_recovery(recovery.clone())
        .with_display_enumerator(move || enum_state.lock().unwrap().clone())
        .with_display_disabler(move |win_name| {
            let mut guard = dis_state.lock().unwrap();
            let remaining = crate::display_topology::plan_disable_display(
                guard.clone(),
                win_name,
                |d| d.windows_name.clone(),
            )?;
            *guard = remaining;
            Ok(true)
        })
        .with_exclusive_display_activator(move |win_name, _virtual_only| {
            act_log.lock().unwrap().push(win_name.to_string());
            let mut guard = act_state.lock().unwrap();
            guard.retain(|d| d.windows_name == win_name);
            Ok(true)
        });
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let addr = server.local_addr();
    let sid = "77777777-7777-4777-8777-777777777771";

    // Disable 1 of 3 monitors -> 2 remain, recovery snapshot exists with super_screen_active=false.
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "disable",
            "key": key3
        })),
    );
    assert_eq!(st, 200, "{j}");
    assert_eq!(j["outputs"].as_array().unwrap().len(), 2);
    if let Some(pending) = recovery.load_pending() {
        assert!(!pending.super_screen_active);
    }

    let (st_inv, inv) = send_mtls_http(addr, &client_id, "GET", "/v1/displays", None);
    assert_eq!(st_inv, 200);
    assert_eq!(inv["exclusiveDisplay"], false);

    // Subsequent enable-exclusive must succeed (not 409 output_protected).
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "enable",
            "key": key1
        })),
    );
    assert_eq!(st, 200, "{j}");
    assert_eq!(
        *activated_targets.lock().unwrap(),
        vec![r"\\.\DISPLAY1".to_string()]
    );
    assert_eq!(j["outputs"].as_array().unwrap().len(), 1);

    let (st_inv2, inv2) = send_mtls_http(addr, &client_id, "GET", "/v1/displays", None);
    assert_eq!(st_inv2, 200);
    assert_eq!(inv2["exclusiveDisplay"], true);

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_failed_disable_cleans_up_snapshot_and_does_not_mark_exclusive() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-b151-faildis-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "AndroidClient", true)
        .unwrap();

    let recovery = crate::recovery::DisplayRecoveryJournal::new(dir.join("recovery.json"));
    let key1 = capture_key_hex(r"\\.\DISPLAY1");
    let key2 = capture_key_hex(r"\\.\DISPLAY2");
    let displays_state = Arc::new(Mutex::new(vec![
        make_test_physical_display(0, "phys-1", "Monitor 1", r"\\.\DISPLAY1", 0, true),
        make_test_physical_display(1, "phys-2", "Monitor 2", r"\\.\DISPLAY2", 1920, false),
    ]));

    let enum_state = displays_state.clone();
    let act_state = displays_state.clone();

    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id)
        .with_recovery(recovery.clone())
        .with_display_enumerator(move || enum_state.lock().unwrap().clone())
        .with_display_disabler(|_win_name| Err(anyhow::anyhow!("ccd disable failed")))
        .with_exclusive_display_activator(move |win_name, _virtual_only| {
            let mut guard = act_state.lock().unwrap();
            guard.retain(|d| d.windows_name == win_name);
            Ok(true)
        });
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let addr = server.local_addr();
    let sid = "77777777-7777-4777-8777-777777777772";

    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "disable",
            "key": key2
        })),
    );
    assert_eq!(st, 409, "{j}");
    assert_eq!(j["error"], "output_unavailable");
    assert!(recovery.load_pending().is_none());

    let (st_inv, inv) = send_mtls_http(addr, &client_id, "GET", "/v1/displays", None);
    assert_eq!(st_inv, 200);
    assert_eq!(inv["exclusiveDisplay"], false);

    // Subsequent enable must still succeed.
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "enable",
            "key": key1
        })),
    );
    assert_eq!(st, 200, "{j}");

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_enable_ok_false_returns_409_without_marking_exclusive() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-b151-enfalse-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "AndroidClient", true)
        .unwrap();

    let recovery = crate::recovery::DisplayRecoveryJournal::new(dir.join("recovery.json"));
    let key1 = capture_key_hex(r"\\.\DISPLAY1");
    let displays_state = Arc::new(Mutex::new(vec![
        make_test_physical_display(0, "phys-1", "Monitor 1", r"\\.\DISPLAY1", 0, true),
        make_test_physical_display(1, "phys-2", "Monitor 2", r"\\.\DISPLAY2", 1920, false),
    ]));
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let enum_state = displays_state.clone();
    let act_state = displays_state.clone();
    let act_attempts = attempts.clone();

    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id)
        .with_recovery(recovery.clone())
        .with_display_enumerator(move || enum_state.lock().unwrap().clone())
        .with_exclusive_display_activator(move |win_name, _virtual_only| {
            let n = act_attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                return Ok(false);
            }
            let mut guard = act_state.lock().unwrap();
            guard.retain(|d| d.windows_name == win_name);
            Ok(true)
        });
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let addr = server.local_addr();
    let sid = "77777777-7777-4777-8777-777777777773";

    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "enable",
            "key": key1
        })),
    );
    assert_eq!(st, 409, "{j}");
    assert_eq!(j["error"], "output_unavailable");
    assert!(recovery.load_pending().is_none());

    let (st_inv, inv) = send_mtls_http(addr, &client_id, "GET", "/v1/displays", None);
    assert_eq!(st_inv, 200);
    assert_eq!(inv["exclusiveDisplay"], false);

    // Second enable (returning Ok(true)) must succeed, proving exclusive_display wasn't set.
    let (st2, j2) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "enable",
            "key": key1
        })),
    );
    assert_eq!(st2, 200, "{j2}");

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_enable_and_capture_reject_unknown_key_consistently_with_disable() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-target-consistency-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "AndroidClient", true)
        .unwrap();

    let recovery = crate::recovery::DisplayRecoveryJournal::new(dir.join("recovery.json"));
    let displays_state = Arc::new(Mutex::new(vec![
        make_test_physical_display(0, "phys-1", "Monitor 1", r"\\.\DISPLAY1", 0, true),
        make_test_physical_display(1, "phys-2", "Monitor 2", r"\\.\DISPLAY2", 1920, false),
    ]));
    let activated = Arc::new(Mutex::new(Vec::<String>::new()));

    let enum_state = displays_state.clone();
    let act_log = activated.clone();
    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id)
        .with_recovery(recovery)
        .with_display_enumerator(move || enum_state.lock().unwrap().clone())
        .with_exclusive_display_activator(move |win_name, _| {
            act_log.lock().unwrap().push(win_name.to_string());
            Ok(true)
        });
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let addr = server.local_addr();
    let sid = "88888888-8888-4888-8888-888888888881";
    let unknown_key = "f".repeat(64);

    for action in ["enable", "disable", "capture"] {
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/session",
            Some(&serde_json::json!({
                "sessionId": sid,
                "action": action,
                "key": unknown_key
            })),
        );
        assert_eq!(st, 409, "action={action} resp={j}");
        assert_eq!(j["error"], "output_unavailable", "action={action} resp={j}");
    }
    assert!(
        activated.lock().unwrap().is_empty(),
        "enable with unknown key must not fall back to active_display"
    );

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_enable_and_disable_use_unified_display_recovery_snapshot_failed_code() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-snap-err-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    // Point recovery journal path at an existing directory so saving the snapshot fails deterministically.
    let unwritable_journal_dir = dir.join("recovery-as-dir");
    std::fs::create_dir_all(&unwritable_journal_dir).unwrap();

    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "AndroidClient", true)
        .unwrap();

    let recovery = crate::recovery::DisplayRecoveryJournal::new(unwritable_journal_dir);
    let key1 = capture_key_hex(r"\\.\DISPLAY1");
    let key2 = capture_key_hex(r"\\.\DISPLAY2");
    let displays_state = Arc::new(Mutex::new(vec![
        make_test_physical_display(0, "phys-1", "Monitor 1", r"\\.\DISPLAY1", 0, true),
        make_test_physical_display(1, "phys-2", "Monitor 2", r"\\.\DISPLAY2", 1920, false),
    ]));

    let enum_state = displays_state.clone();
    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id)
        .with_recovery(recovery)
        .with_display_enumerator(move || enum_state.lock().unwrap().clone())
        .with_exclusive_display_activator(|_, _| Ok(true))
        .with_display_disabler(|_| Ok(true));
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let addr = server.local_addr();
    let sid = "88888888-8888-4888-8888-888888888882";

    let (st_en, j_en) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "enable",
            "key": key1
        })),
    );
    assert_eq!(st_en, 503, "{j_en}");
    assert_eq!(j_en["error"], "display_recovery_snapshot_failed");

    let (st_dis, j_dis) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "disable",
            "key": key2
        })),
    );
    assert_eq!(st_dis, 503, "{j_dis}");
    assert_eq!(j_dis["error"], "display_recovery_snapshot_failed");

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

fn make_test_virtual_display(
    capture_index: u32,
    device_id: &str,
    name: &str,
    windows_name: &str,
    x: i32,
) -> CompanionDisplay {
    CompanionDisplay {
        capture_index,
        device_id: device_id.to_string(),
        name: name.to_string(),
        windows_name: windows_name.to_string(),
        session_output_key: Some(capture_key_hex(windows_name)),
        bounds: Some(CompanionBounds {
            x,
            y: 0,
            width: 1920,
            height: 1080,
        }),
        width: 1920,
        height: 1080,
        refresh_rate: 60,
        is_primary: false,
        is_virtual: true,
        is_selected: false,
        scale_percent: Some(100),
        scale_options: vec![100, 125, 150],
        modes: Vec::new(),
    }
}

#[test]
fn session_enable_physical_exclusive_disables_other_virtual_display_and_clears_virtual_extension() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-excl-vdd-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "AndroidClient", true)
        .unwrap();

    let recovery = crate::recovery::DisplayRecoveryJournal::new(dir.join("recovery.json"));
    let key1 = capture_key_hex(r"\\.\DISPLAY1");
    let displays_state = Arc::new(Mutex::new(vec![
        make_test_physical_display(0, "phys-1", "Primary Monitor", r"\\.\DISPLAY1", 0, true),
        make_test_physical_display(1, "phys-2", "Secondary Monitor", r"\\.\DISPLAY2", 1920, false),
        make_test_virtual_display(2, MANAGED_VIRTUAL_DISPLAY_ID, "PiuLink Virtual Display", r"\\.\DISPLAY3", 3840),
    ]));
    let activated_targets: Arc<Mutex<Vec<(String, bool)>>> = Arc::new(Mutex::new(Vec::new()));
    let vdd_disable_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let enum_state = displays_state.clone();
    let act_state = displays_state.clone();
    let act_log = activated_targets.clone();
    let vdd_calls = vdd_disable_calls.clone();
    let vdd_state = displays_state.clone();

    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id)
        .with_recovery(recovery.clone())
        .with_virtual_extension_active(true)
        .with_display_enumerator(move || enum_state.lock().unwrap().clone())
        .with_exclusive_display_activator(move |win_name, virtual_only| {
            act_log.lock().unwrap().push((win_name.to_string(), virtual_only));
            let mut guard = act_state.lock().unwrap();
            // Simulate CCD isolating target physical display (detaching other physical displays).
            guard.retain(|d| d.windows_name == win_name || d.is_virtual);
            Ok(true)
        })
        .with_virtual_display_disabler(move || {
            vdd_calls.fetch_add(1, Ordering::SeqCst);
            let mut guard = vdd_state.lock().unwrap();
            guard.retain(|d| !d.is_virtual);
            Ok(())
        });
    let ctx_check = ctx.clone();
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let addr = server.local_addr();
    let sid = "88888888-8888-4888-8888-888888888883";

    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "enable",
            "key": key1
        })),
    );
    assert_eq!(st, 200, "{j}");
    assert_eq!(
        *activated_targets.lock().unwrap(),
        vec![(r"\\.\DISPLAY1".to_string(), false)]
    );
    assert_eq!(
        vdd_disable_calls.load(Ordering::SeqCst),
        1,
        "enabling exclusive physical display must turn off the active virtual display"
    );
    let outputs = j["outputs"].as_array().expect("outputs array");
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0]["key"], key1);
    assert_eq!(outputs[0]["virtual"], false);
    assert!(ctx_check.is_exclusive_display());
    assert!(
        !ctx_check.is_virtual_extension_active(),
        "virtual_extension_active must be cleared when focusing exclusively on physical display"
    );
    assert_eq!(j["superScreenActive"], true);
    if let Some(vext) = j.get("virtualExtension") {
        assert_eq!(vext["active"], false);
    }

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_enable_physical_exclusive_disables_stubborn_extra_virtual_via_disabler() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-excl-extra-virt-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "AndroidClient", true)
        .unwrap();

    let key1 = capture_key_hex(r"\\.\DISPLAY1");
    let displays_state = Arc::new(Mutex::new(vec![
        make_test_physical_display(0, "phys-1", "Primary Monitor", r"\\.\DISPLAY1", 0, true),
        make_test_virtual_display(1, "extra-virt-1", "Extra Virtual Display", r"\\.\DISPLAY4", 1920),
    ]));
    let disabled_via_ccd: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

    let enum_state = displays_state.clone();
    let dis_state = displays_state.clone();
    let dis_log = disabled_via_ccd.clone();

    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id)
        .with_display_enumerator(move || enum_state.lock().unwrap().clone())
        .with_exclusive_display_activator(|_, _| Ok(true))
        .with_virtual_display_disabler(|| Ok(()))
        .with_display_disabler(move |win_name| {
            dis_log.lock().unwrap().push(win_name.to_string());
            let mut guard = dis_state.lock().unwrap();
            guard.retain(|d| !d.windows_name.eq_ignore_ascii_case(win_name));
            Ok(true)
        });
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let addr = server.local_addr();
    let sid = "88888888-8888-4888-8888-888888888884";

    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "enable",
            "key": key1
        })),
    );
    assert_eq!(st, 200, "{j}");
    assert_eq!(
        *disabled_via_ccd.lock().unwrap(),
        vec![r"\\.\DISPLAY4".to_string()],
        "any remaining active virtual display must be disabled so only target remains"
    );
    let outputs = j["outputs"].as_array().expect("outputs array");
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0]["key"], key1);

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn session_enable_virtual_target_does_not_teardown_managed_vdd() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-excl-virt-target-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "AndroidClient", true)
        .unwrap();

    let key_virt = capture_key_hex(r"\\.\DISPLAY2");
    let displays_state = Arc::new(Mutex::new(vec![
        make_test_physical_display(0, "phys-1", "Primary Monitor", r"\\.\DISPLAY1", 0, true),
        make_test_virtual_display(1, MANAGED_VIRTUAL_DISPLAY_ID, "PiuLink Virtual Display", r"\\.\DISPLAY2", 1920),
    ]));
    let activated_targets: Arc<Mutex<Vec<(String, bool)>>> = Arc::new(Mutex::new(Vec::new()));
    let vdd_disable_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let enum_state = displays_state.clone();
    let act_state = displays_state.clone();
    let act_log = activated_targets.clone();
    let vdd_calls = vdd_disable_calls.clone();

    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id)
        .with_display_enumerator(move || enum_state.lock().unwrap().clone())
        .with_exclusive_display_activator(move |win_name, virtual_only| {
            act_log.lock().unwrap().push((win_name.to_string(), virtual_only));
            let mut guard = act_state.lock().unwrap();
            guard.retain(|d| d.windows_name == win_name);
            Ok(true)
        })
        .with_virtual_display_disabler(move || {
            vdd_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let addr = server.local_addr();
    let sid = "88888888-8888-4888-8888-888888888885";

    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "enable",
            "key": key_virt
        })),
    );
    assert_eq!(st, 200, "{j}");
    assert_eq!(
        *activated_targets.lock().unwrap(),
        vec![(r"\\.\DISPLAY2".to_string(), true)]
    );
    assert_eq!(
        vdd_disable_calls.load(Ordering::SeqCst),
        0,
        "targeting a virtual display must never tear down managed VDD"
    );
    let outputs = j["outputs"].as_array().expect("outputs array");
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0]["key"], key_virt);

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn clipboard_concurrent_stale_sequence_never_calls_writer() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-clipboard-stale-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .register_device(&client_id.fingerprint_sha256_upper, "Tester", true)
        .unwrap();

    let writes: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let writes_cb = writes.clone();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = Arc::new(Mutex::new(release_rx));

    let ctx = CompanionContext::new(host_id.fingerprint_sha256_upper.clone())
        .with_authority(auth)
        .with_tls_identity(&host_id)
        .with_clipboard_reader(|| Ok(ClipboardReadOutcome::Text(None)))
        .with_clipboard_writer(move |text| {
            writes_cb.lock().unwrap().push(text.to_string());
            if text == "first" {
                let _ = started_tx.send(());
                let _ = release_rx.lock().unwrap().recv_timeout(Duration::from_secs(2));
            }
            Ok(())
        });
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx).unwrap();
    let addr = server.local_addr();

    let c1 = client_id.clone();
    let h1 = std::thread::spawn(move || {
        send_mtls_http(
            addr,
            &c1,
            "POST",
            "/v1/displays/clipboard",
            Some(&serde_json::json!({"text": "first", "sequence": 1})),
        )
    });
    started_rx.recv_timeout(Duration::from_secs(2)).unwrap();

    let c2 = client_id;
    let h2 = std::thread::spawn(move || {
        send_mtls_http(
            addr,
            &c2,
            "POST",
            "/v1/displays/clipboard",
            Some(&serde_json::json!({"text": "stale", "sequence": 1})),
        )
    });
    std::thread::sleep(Duration::from_millis(80));
    let _ = release_tx.send(());

    let (st1, j1) = h1.join().unwrap();
    let (st2, j2) = h2.join().unwrap();
    assert_eq!(st1, 200);
    assert_eq!(st2, 200);
    assert_eq!(j1["applied"], true);
    assert_eq!(j2["applied"], false);
    assert_eq!(
        *writes.lock().unwrap(),
        vec!["first".to_string()],
        "stale concurrent caller must never reach OS clipboard writer"
    );

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn device_access_temp_password_is_one_time_and_expires_after_single_use() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-temp-once-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::generate().unwrap();
    let client_a = HostTlsIdentity::generate().unwrap();
    let client_b = HostTlsIdentity::generate().unwrap();

    let auth = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("da-temp-once.json")).unwrap(),
    ));
    auth.lock()
        .unwrap()
        .set_password(None, "PermanentPass2026!")
        .unwrap();
    let first_temp = auth.lock().unwrap().temp_password();

    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_authority(auth.clone())
        .with_tls_identity(&host_id);
    let mut srv =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx).unwrap();

    // 1. First use of temporary password succeeds without requesting owner approval.
    let resp1 = send_device_access_tls_proof(
        srv.local_addr(),
        &client_a,
        &serde_json::json!({
            "name": "Client A",
            "password": first_temp,
            "requestApproval": false
        }),
    );
    assert_eq!(resp1["status"], "Authorized");
    assert_eq!(resp1["method"], "password");
    assert!(resp1["launchPermit"].as_str().is_some());

    // Temporary password must have rotated immediately after use.
    let rotated_temp = auth.lock().unwrap().temp_password();
    assert!(
        !rotated_temp.eq_ignore_ascii_case(&first_temp),
        "temporary password must rotate immediately after a single successful use"
    );

    // 2. Second use of the SAME temporary password must fail as expired/rejected.
    let resp2 = send_device_access_tls_proof(
        srv.local_addr(),
        &client_b,
        &serde_json::json!({
            "name": "Client B",
            "password": first_temp,
            "requestApproval": false
        }),
    );
    assert_eq!(resp2["status"], "PasswordRejected");
    assert!(resp2["launchPermit"].is_null());

    // 3. Permanent password must remain reusable and must NOT rotate the temporary password.
    let resp_perm1 = send_device_access_tls_proof(
        srv.local_addr(),
        &client_b,
        &serde_json::json!({
            "name": "Client B",
            "password": "PermanentPass2026!",
            "requestApproval": false
        }),
    );
    assert_eq!(resp_perm1["status"], "Authorized");
    assert_eq!(auth.lock().unwrap().temp_password(), rotated_temp);

    let resp_perm2 = send_device_access_tls_proof(
        srv.local_addr(),
        &client_b,
        &serde_json::json!({
            "name": "Client B",
            "password": "PermanentPass2026!",
            "requestApproval": false
        }),
    );
    assert_eq!(resp_perm2["status"], "Authorized");

    // 4. The newly rotated temporary password works once and then expires again.
    let resp3 = send_device_access_tls_proof(
        srv.local_addr(),
        &client_b,
        &serde_json::json!({
            "name": "Client B",
            "password": rotated_temp,
            "requestApproval": false
        }),
    );
    assert_eq!(resp3["status"], "Authorized");
    let third_temp = auth.lock().unwrap().temp_password();
    assert!(!third_temp.eq_ignore_ascii_case(&rotated_temp));

    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
}
