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
    for action in ["createVdd", "disableVdd", "installMic", "repairDesktop"] {
        let mut req = WireRequest::simple("hostAction");
        req.action_name = Some(action.into());
        let rep = rt.handle_request(req);
        assert!(rep.error.is_none(), "hostAction({action}) must succeed without password: {:?}", rep.error);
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
    assert!(rt.handle_request(set_pwd).state.unwrap().has_password);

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
    let _ = std::fs::remove_dir_all(&dir);
}
