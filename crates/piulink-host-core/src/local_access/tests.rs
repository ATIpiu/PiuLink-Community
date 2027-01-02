use super::*;
use crate::access_authority::DeviceAccessAuthority;
use crate::config::HostConfig;
use crate::recovery::DisplayRecoveryJournal;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use uuid::Uuid;


#[test]
fn windows_autostart_hkcu_round_trip_cleans_up() {
    let test_val = format!("PiuLinkHostTest_{}", Uuid::new_v4().simple());
    assert!(!query_windows_autostart(&test_val).unwrap());
    set_windows_autostart(&test_val, true, r#""C:\PiuLink\PiuLink.Host.exe" --silent"#)
        .unwrap();
    assert!(query_windows_autostart(&test_val).unwrap());
    set_windows_autostart(&test_val, false, "").unwrap();
    assert!(!query_windows_autostart(&test_val).unwrap());
}

#[test]
fn startup_approved_disabled_detection_and_recovery() {
    assert!(!is_startup_approved_disabled(&[]));
    assert!(!is_startup_approved_disabled(&[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
    assert!(!is_startup_approved_disabled(&[0x06, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
    assert!(is_startup_approved_disabled(&[0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
    assert!(is_startup_approved_disabled(&[0x07, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));

    // End-to-end HKCU StartupApproved\Run override test with automatic cleanup.
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        REG_BINARY, REG_OPTION_NON_VOLATILE,
    };
    let test_val = format!("PiuLinkApprovedTest_{}", Uuid::new_v4().simple());
    set_windows_autostart(&test_val, true, r#""C:\PiuLink\PiuLink.Client.Rust.exe" --silent"#)
        .unwrap();
    assert!(query_windows_autostart(&test_val).unwrap());

    // Simulate Task Manager disabling the Run entry via StartupApproved\Run.
    let subkey: Vec<u16> = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let val_w: Vec<u16> = test_val.encode_utf16().chain(std::iter::once(0)).collect();
    let disabled_blob: [u8; 12] = [0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut hkey: HKEY = std::ptr::null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null_mut(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null_mut(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, ERROR_SUCCESS);
    let set_rc = unsafe {
        RegSetValueExW(
            hkey,
            val_w.as_ptr(),
            0,
            REG_BINARY,
            disabled_blob.as_ptr(),
            disabled_blob.len() as u32,
        )
    };
    unsafe { RegCloseKey(hkey) };
    assert_eq!(set_rc, ERROR_SUCCESS);

    // Query must now report disabled despite the HKCU\...\Run value still existing.
    assert!(!query_windows_autostart(&test_val).unwrap());

    // Re-enabling via set_windows_autostart must clear the StartupApproved\Run block.
    set_windows_autostart(&test_val, true, r#""C:\PiuLink\PiuLink.Client.Rust.exe" --silent"#)
        .unwrap();
    assert!(query_windows_autostart(&test_val).unwrap());

    // Clean up both Run and StartupApproved\Run.
    set_windows_autostart(&test_val, false, "").unwrap();
    assert!(!query_windows_autostart(&test_val).unwrap());
}

#[test]
fn local_access_password_policy_only_blocks_public_invite_and_trusted_devices_without_password() {
    let dir = std::env::temp_dir().join(format!("piulink-la-policy-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = HostConfig::new(dir.clone());
    let authority = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
    let recovery = DisplayRecoveryJournal::new(dir.join("recovery.json"));
    let stop = Arc::new(AtomicBool::new(false));
    let mut rt = HostRuntimeState::new(config, authority, recovery, stop);

    // Without password: local settings & actions MUST succeed.
    for pref in ["autoStart", "exclusiveDisplay", "staticLowHz", "sessionGuardian", "autoUnlockEnabled"] {
        let mut req = WireRequest::simple("setHostPref");
        req.pref_name = Some(pref.into());
        req.pref_value = Some(true);
        let rep = rt.handle_request(req);
        assert!(rep.error.is_none(), "setHostPref({pref}) must succeed without password: {:?}", rep.error);
    }
    for action in ["createVdd", "repairDesktop"] {
        let mut req = WireRequest::simple("hostAction");
        req.action_name = Some(action.into());
        let rep = rt.handle_request(req);
        assert!(rep.error.is_none(), "hostAction({action}) must succeed without password: {:?}", rep.error);
    }
    for action in [
        "disableVdd",
        "wingetVdd",
        "installMic",
        "openSoundSettings",
        "enableSsh",
        "disableSsh",
        "openWebAccess",
    ] {
        let mut req = WireRequest::simple("hostAction");
        req.action_name = Some(action.into());
        let rep = rt.handle_request(req);
        assert!(
            rep.error.is_some(),
            "hostAction({action}) must fail honestly when allow_shell_launch=false"
        );
        assert_ne!(
            rep.error.as_deref(),
            Some("Host password is required for this operation."),
            "hostAction({action}) must not fail with password error"
        );
    }
    let mut pub_off = WireRequest::simple("setPublic");
    pub_off.public_enabled = Some(false);
    assert!(rt.handle_request(pub_off).error.is_none());

    // Without password: enabling public/P2P invite & trusting devices MUST fail.
    for cmd in ["enableInvite", "rotateInvite"] {
        let rep = rt.handle_request(WireRequest::simple(cmd));
        assert_eq!(
            rep.error.as_deref(),
            Some("Host password is required for this operation."),
            "{cmd} must require a host password when none is set"
        );
    }
    let mut pub_on = WireRequest::simple("setPublic");
    pub_on.public_enabled = Some(true);
    assert_eq!(
        rt.handle_request(pub_on).error.as_deref(),
        Some("Host password is required for this operation.")
    );

    let fp = "AB".repeat(32);
    let mut reg_trusted = WireRequest::simple("registerDevice");
    reg_trusted.device_fingerprint = Some(fp.clone());
    reg_trusted.name = Some("Tablet".into());
    reg_trusted.device_trusted = Some(true);
    assert_eq!(
        rt.handle_request(reg_trusted).error.as_deref(),
        Some("Host password is required for this operation.")
    );

    // Register untrusted device without password, then trusting it MUST fail without password.
    let mut reg_untrusted = WireRequest::simple("registerDevice");
    reg_untrusted.device_fingerprint = Some(fp.clone());
    reg_untrusted.name = Some("Tablet".into());
    reg_untrusted.device_trusted = Some(false);
    assert!(rt.handle_request(reg_untrusted).error.is_none());

    let mut trust_req = WireRequest::simple("trustDevice");
    trust_req.device_fingerprint = Some(fp.clone());
    assert_eq!(
        rt.handle_request(trust_req).error.as_deref(),
        Some("Host password is required for this operation.")
    );

    // Set a host password: now invite, public/P2P, trustDevice, AND local settings all succeed.
    let mut set_pwd = WireRequest::simple("setPassword");
    set_pwd.new_password = Some("SafeHostPass123!".into());
    let changed = rt.handle_request(set_pwd).state.unwrap();
    assert!(changed.has_password);
    assert!(!changed.public_enabled, "setting a password must preserve the public opt-out");

    let mut pref_after = WireRequest::simple("setHostPref");
    pref_after.pref_name = Some("autoStart".into());
    pref_after.pref_value = Some(false);
    assert!(rt.handle_request(pref_after).error.is_none());

    assert!(rt.handle_request(WireRequest::simple("enableInvite")).state.unwrap().enabled);
    assert!(rt.handle_request(WireRequest::simple("rotateInvite")).state.unwrap().enabled);

    let mut pub_on2 = WireRequest::simple("setPublic");
    pub_on2.public_enabled = Some(true);
    assert!(rt.handle_request(pub_on2).state.unwrap().public_enabled);

    // trustDevice MUST require explicit password verification even after password is set.
    let mut trust_no_pwd = WireRequest::simple("trustDevice");
    trust_no_pwd.device_fingerprint = Some(fp.clone());
    assert_eq!(
        rt.handle_request(trust_no_pwd).error.as_deref(),
        Some("Host password is required for this operation.")
    );

    let mut trust_ok = WireRequest::simple("trustDevice");
    trust_ok.device_fingerprint = Some(fp.clone());
    trust_ok.password = Some("SafeHostPass123!".into());
    assert!(rt.handle_request(trust_ok).error.is_none());

    // Resetting host password clears active stream count (disconnects active sessions).
    rt.active_stream_count = 1;
    let mut reset_pwd = WireRequest::simple("setPassword");
    reset_pwd.new_password = Some("SafeHostPass456!".into());
    assert!(rt.handle_request(reset_pwd).error.is_none());
    assert_eq!(rt.active_stream_count, 0);

    // Explicitly providing a wrong password still fails.
    let mut bad_pub = WireRequest::simple("setPublic");
    bad_pub.public_enabled = Some(true);
    bad_pub.password = Some("WrongPassword99".into());
    assert!(rt.handle_request(bad_pub).error.is_some());

    // "approve" and "rejectApproval" must succeed locally without requiring a password even when a host password is set.
    let pending = rt
        .handle_request(WireRequest::simple("createApproval"))
        .state
        .unwrap()
        .approval
        .expect("pending approval created");
    let mut approve_req = WireRequest::simple("approve");
    approve_req.approval = Some(pending.id.to_string());
    let approve_rep = rt.handle_request(approve_req);
    assert!(
        approve_rep.error.is_none(),
        "approve must not require password: {:?}",
        approve_rep.error
    );

    let pending2 = rt
        .handle_request(WireRequest::simple("createApproval"))
        .state
        .unwrap()
        .approval
        .expect("second pending approval created");
    let mut reject_req = WireRequest::simple("rejectApproval");
    reject_req.approval = Some(pending2.id.to_string());
    let reject_rep = rt.handle_request(reject_req);
    assert!(
        reject_rep.error.is_none(),
        "rejectApproval must not require password: {:?}",
        reject_rep.error
    );

    // "clearPassword" must disable invite and reset public_enabled = false.
    let mut clear_req = WireRequest::simple("clearPassword");
    clear_req.password = Some("SafeHostPass456!".into());
    let cleared_state = rt
        .handle_request(clear_req)
        .state
        .expect("clearPassword should succeed");
    assert!(!cleared_state.has_password);
    assert!(!cleared_state.enabled, "clearPassword must disable invite");
    assert!(
        !cleared_state.public_enabled,
        "clearPassword must disable public_enabled"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn open_file_name_buffer_parses_single_and_multi_selection_and_static_low_hz_persists() {
    let single: Vec<u16> = "C:\\Users\\demo\\report.pdf\0\0".encode_utf16().collect();
    assert_eq!(
        parse_open_file_name_buffer(&single),
        vec![PathBuf::from(r"C:\Users\demo\report.pdf")]
    );

    let multi: Vec<u16> = "C:\\Users\\demo\0a.txt\0b.png\0\0".encode_utf16().collect();
    assert_eq!(
        parse_open_file_name_buffer(&multi),
        vec![
            PathBuf::from(r"C:\Users\demo\a.txt"),
            PathBuf::from(r"C:\Users\demo\b.png"),
        ]
    );

    let empty: Vec<u16> = vec![0, 0];
    assert!(parse_open_file_name_buffer(&empty).is_empty());

    // Verify staticLowHz preference persists to disk.
    let dir = std::env::temp_dir().join(format!("piulink-static-low-hz-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = HostConfig::new(dir.clone());
    let auth = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
    let rec = DisplayRecoveryJournal::new(dir.join("recovery.json"));
    let mut rt = HostRuntimeState::new(cfg.clone(), auth, rec, Arc::new(AtomicBool::new(false)));
    let mut req = WireRequest::simple("setHostPref");
    req.pref_name = Some("staticLowHz".into());
    req.pref_value = Some(true);
    assert!(rt.handle_request(req).error.is_none());
    assert!(cfg.load_preferences().static_low_hz);
    assert!(cfg.load_static_low_hz());

    // #073: smartDisplay must NOT overwrite recoverWindows.
    let mut rec_on = WireRequest::simple("setHostPref");
    rec_on.pref_name = Some("recoverWindows".into());
    rec_on.pref_value = Some(true);
    assert!(rt.handle_request(rec_on).error.is_none());
    let mut smart_off = WireRequest::simple("setHostPref");
    smart_off.pref_name = Some("smartDisplay".into());
    smart_off.pref_value = Some(false);
    assert!(rt.handle_request(smart_off).error.is_none());
    assert!(!cfg.load_smart_display());
    assert!(cfg.load_recover_windows());

    // #074: disableVdd under !allow_shell_launch must NOT clear exclusiveDisplay.
    let mut excl_on = WireRequest::simple("setHostPref");
    excl_on.pref_name = Some("exclusiveDisplay".into());
    excl_on.pref_value = Some(true);
    assert!(rt.handle_request(excl_on).error.is_none());
    let mut dis_vdd = WireRequest::simple("hostAction");
    dis_vdd.action_name = Some("disableVdd".into());
    assert!(rt.handle_request(dis_vdd).error.is_some());
    assert!(cfg.load_preferences().exclusive_display);

    // #060: revealPassword must be refused while a remote stream is active.
    let mut set_pwd = WireRequest::simple("setPassword");
    set_pwd.new_password = Some("CorrectHorseBattery9!".into());
    assert!(rt.handle_request(set_pwd).error.is_none());
    rt.active_stream_count = 1;
    let reveal = rt.handle_request(WireRequest::simple("revealPassword"));
    assert!(
        reveal.error.as_deref().is_some_and(|e| e.contains("active")),
        "expected active stream refusal, got: {:?}",
        reveal.error
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn local_access_server_returns_promptly_on_external_shutdown_without_workers() {
    let dir = std::env::temp_dir().join(format!("piulink-la-pipe-stop-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = HostConfig::new(dir.clone());
    let auth = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
    let rec = DisplayRecoveryJournal::new(dir.join("recovery.json"));
    let stop = Arc::new(AtomicBool::new(false));
    let state = Arc::new(std::sync::Mutex::new(HostRuntimeState::new(
        cfg,
        auth,
        rec,
        stop.clone(),
    )));

    let pipe_name = format!("PiuLink.Host.StopTest.{}", Uuid::new_v4().simple());
    let server = LocalAccessServer::new(&pipe_name, state);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let handle = std::thread::spawn(move || {
        let res = server.serve_blocking();
        let _ = done_tx.send(res);
    });

    // Give serve_blocking time to enter overlapped ConnectNamedPipe with zero clients/workers.
    std::thread::sleep(std::time::Duration::from_millis(80));

    // Verify a normal request round-trip over overlapped pipe works before shutdown.
    let status_reply = LocalAccessClient::send(&pipe_name, &WireRequest::simple("status"), 2000)
        .expect("status request should succeed over overlapped named pipe");
    assert!(status_reply.error.is_none(), "{:?}", status_reply.error);

    // Wait briefly so the accept loop is idle in ConnectNamedPipe again with no workers.
    std::thread::sleep(std::time::Duration::from_millis(80));
    stop.store(true, std::sync::atomic::Ordering::SeqCst);

    let res = done_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("serve_blocking must return promptly when stop flag is set without workers");
    assert!(res.is_ok(), "serve_blocking returned error: {res:?}");
    handle.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn revocation_commands_immediately_invalidate_active_sessions_and_rotate_transfer_token() {
    let dir = std::env::temp_dir().join(format!("piulink-la-revoke-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = HostConfig::new(dir.clone());
    let mut auth = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
    let peer_fp = "AABBCCDD00112233445566778899AABBCCDDEEFF00112233445566778899AABB";
    auth.register_device(peer_fp, "Phone", true).unwrap();
    let rec = DisplayRecoveryJournal::new(dir.join("recovery.json"));
    let mut rt = HostRuntimeState::new(cfg, auth, rec, Arc::new(AtomicBool::new(false)));

    let initial_ft_token = rt.file_transfer.load_or_create().unwrap().token;
    let events: Arc<std::sync::Mutex<Vec<Option<String>>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    rt.on_session_revoked = Some(Arc::new({
        let events = events.clone();
        move |fp| {
            events.lock().unwrap().push(fp.map(ToOwned::to_owned));
        }
    }));

    // 1. revokeDeviceTrust fires callback for that peer and clears active_stream_count.
    rt.active_stream_count = 1;
    let mut req = WireRequest::simple("revokeDeviceTrust");
    req.device_fingerprint = Some(peer_fp.to_string());
    assert!(rt.handle_request(req).error.is_none());
    assert_eq!(rt.active_stream_count, 0);
    assert_eq!(*events.lock().unwrap(), vec![Some(peer_fp.to_string())]);

    // 2. removeDevice fires callback for that peer and clears active_stream_count.
    rt.active_stream_count = 1;
    let mut req = WireRequest::simple("removeDevice");
    req.device_fingerprint = Some(peer_fp.to_string());
    assert!(rt.handle_request(req).error.is_none());
    assert_eq!(rt.active_stream_count, 0);
    assert_eq!(
        *events.lock().unwrap(),
        vec![Some(peer_fp.to_string()), Some(peer_fp.to_string())]
    );

    // 3. setPassword fires global revocation (None), clears active_stream_count, and rotates file transfer token.
    rt.active_stream_count = 1;
    let mut req = WireRequest::simple("setPassword");
    req.new_password = Some("NewHostPass123!".to_string());
    assert!(rt.handle_request(req).error.is_none());
    assert_eq!(rt.active_stream_count, 0);
    let token_after_set = rt.file_transfer.load_or_create().unwrap().token;
    assert_ne!(token_after_set, initial_ft_token);
    assert_eq!(events.lock().unwrap().last(), Some(&None));

    // 4. clearPassword fires global revocation (None) and rotates file transfer token again.
    rt.active_stream_count = 1;
    let mut req = WireRequest::simple("clearPassword");
    req.password = Some("NewHostPass123!".to_string());
    assert!(rt.handle_request(req).error.is_none());
    assert_eq!(rt.active_stream_count, 0);
    let token_after_clear = rt.file_transfer.load_or_create().unwrap().token;
    assert_ne!(token_after_clear, token_after_set);
    assert_eq!(events.lock().unwrap().len(), 4);
    assert_eq!(events.lock().unwrap().last(), Some(&None));

    // 5. rotateTempPassword & setTempPassword also fire global revocation (None) and clear active_stream_count.
    rt.active_stream_count = 1;
    assert!(rt.handle_request(WireRequest::simple("rotateTempPassword")).error.is_none());
    assert_eq!(rt.active_stream_count, 0);
    assert_eq!(events.lock().unwrap().len(), 5);
    assert_eq!(events.lock().unwrap().last(), Some(&None));

    rt.active_stream_count = 1;
    let mut set_temp = WireRequest::simple("setTempPassword");
    set_temp.new_password = Some("temp99".to_string());
    assert!(rt.handle_request(set_temp).error.is_none());
    assert_eq!(rt.active_stream_count, 0);
    assert_eq!(events.lock().unwrap().len(), 6);
    assert_eq!(events.lock().unwrap().last(), Some(&None));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn web_access_service_url_prefers_domain_and_status_refreshes_physical_display_cache() {
    let servers = vec![
        "https://47.93.41.226:8443/piulink/".to_string(),
        "https://atipiu.org:8443/piulink/".to_string(),
    ];
    assert_eq!(
        super::runtime::select_web_access_service_url(&servers),
        "https://atipiu.org:8443/piulink/"
    );
    let ip_only = vec!["https://47.93.41.226:8443".to_string()];
    assert_eq!(
        super::runtime::select_web_access_service_url(&ip_only),
        "https://47.93.41.226:8443/piulink/"
    );

    let dir = std::env::temp_dir().join(format!("piulink-la-phys-refresh-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = HostConfig::new(dir.clone());
    let auth = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
    let rec = DisplayRecoveryJournal::new(dir.join("recovery.json"));
    let mut rt = HostRuntimeState::new(cfg, auth, rec, Arc::new(AtomicBool::new(false)));

    let live_phys = crate::companion::has_active_physical_display();
    rt.cached_has_physical_display = !live_phys;
    let reply = rt.handle_request(WireRequest::simple("status"));
    assert_eq!(reply.state.unwrap().has_physical_display, live_phys);
    assert_eq!(rt.cached_has_physical_display, live_phys);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wire_state_exposes_vigembus_installed_in_json() {
    let dir = std::env::temp_dir().join(format!("piulink-la-vigem-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = HostConfig::new(dir.clone());
    let authority = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
    let recovery = DisplayRecoveryJournal::new(dir.join("recovery.json"));
    let stop = Arc::new(AtomicBool::new(false));
    let mut rt = HostRuntimeState::new(config, authority, recovery, stop);

    let state_false = rt.snapshot_state(false, false, None, false);
    let json_false = serde_json::to_value(&state_false).unwrap();
    assert_eq!(json_false.get("vigembusInstalled"), Some(&serde_json::Value::Bool(false)));

    rt.cached_vdev.vigembus_installed = true;
    let state_true = rt.snapshot_state(false, false, None, false);
    let json_true = serde_json::to_value(&state_true).unwrap();
    assert_eq!(json_true.get("vigembusInstalled"), Some(&serde_json::Value::Bool(true)));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn handle_request_unlocked_dispatches_slow_commands_without_busy_deadlock() {
    let dir = std::env::temp_dir().join(format!("piulink-la-unlocked-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = HostConfig::new(dir.clone());
    let authority = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
    let recovery = DisplayRecoveryJournal::new(dir.join("recovery.json"));
    let stop = Arc::new(AtomicBool::new(false));
    let rt = HostRuntimeState::new(config, authority, recovery, stop.clone());
    let shared = Arc::new(std::sync::Mutex::new(rt));

    // Concurrent status + virtualDevices + refreshStatus + diagnostics must all succeed
    // without returning "Host is busy handling another request."
    let timeout = std::time::Duration::from_secs(5);
    let mut handles = Vec::new();
    for cmd in ["status", "virtualDevices", "diagnostics"] {
        let s = shared.clone();
        let st = stop.clone();
        let c = cmd.to_string();
        handles.push(std::thread::spawn(move || {
            HostRuntimeState::handle_request_unlocked(&s, WireRequest::simple(&c), timeout, &st)
        }));
    }
    let mut refresh = WireRequest::simple("hostAction");
    refresh.action_name = Some("refreshStatus".into());
    let s = shared.clone();
    let st = stop.clone();
    handles.push(std::thread::spawn(move || {
        HostRuntimeState::handle_request_unlocked(&s, refresh, timeout, &st)
    }));

    for h in handles {
        let reply = h.join().unwrap();
        assert!(
            reply.error.is_none(),
            "unexpected unlocked dispatch error: {:?}",
            reply.error
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}
