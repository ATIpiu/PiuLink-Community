use piulink_apple_app::actions::AppleAppController;
use piulink_apple_app::c_abi::{
    pl_apple_app_create, pl_apple_app_destroy, pl_apple_app_dispatch_ios_json,
    pl_apple_app_dispatch_mac_json, pl_apple_app_free_string, pl_apple_app_state_json,
};
use piulink_apple_app::state::{AuthorizedDevice, DiscoveredHost, DisplayOption, PendingApproval};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::ffi::{CStr, CString};
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn extract_quoted_tokens(src: &str, prefix: &str, quote: char) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = src;
    while let Some(idx) = rest.find(prefix) {
        rest = &rest[idx + prefix.len()..];
        if let Some(end) = rest.find(quote) {
            let token = &rest[..end];
            if !token.is_empty()
                && !token.contains('$')
                && !token.contains('{')
                && !token.contains(' ')
            {
                out.insert(token.to_owned());
            }
            rest = &rest[end + 1..];
        } else {
            break;
        }
    }
    out
}

fn make_payload_for_mac_action(action: &str, dev_id: &str, route_id: &str) -> Value {
    match action {
        "select" | "remove" => json!({ "id": dev_id }),
        "toggle-favorite" => json!({ "app": "Desktop" }),
        "save-new" => {
            json!({ "name": "Studio Mac", "address": "192.168.1.50", "port": "48989" })
        }
        "save-found" => json!({ "index": "0" }),
        "paste" => json!({}),
        "save-remark" => json!({ "id": dev_id, "remark": "主力开发机" }),
        "save-address" => json!({ "id": dev_id, "address": "192.168.1.55:48989" }),
        "route-add" => {
            json!({ "label": "Tailscale", "address": "100.64.0.9:48989", "useP2p": false })
        }
        "route-select" | "delete-route" => json!({ "routeId": route_id }),
        "rename-route" | "route-rename" => {
            json!({ "routeId": route_id, "label": "高速直连" })
        }
        "use-history" => json!({ "index": "0" }),
        "reset-host-settings" => json!({ "scope": dev_id }),
        "select-display" => json!({ "displayId": "display-1" }),
        "save-settings" | "pick-engine" => json!({ "enginePath": "/usr/local/bin/piulink" }),
        "save-custom-port" => json!({ "port": 49010 }),
        "save-wake-mac" => json!({ "mac": "AA:BB:CC:DD:EE:FF" }),
        "live-apply-mode" => json!({ "mode": "2560x1440@120" }),
        "live-cmd" | "live-command" => json!({ "cmd": "toggle-hud" }),
        "send-shortcut" => json!({ "modifiers": ["ctrl"], "keycode": "KeyC" }),
        "transfer-download" => json!({ "path": "/tmp/demo.txt", "name": "demo.txt" }),
        "transfer" | "transfer-folder" | "host-send-files" | "send-file" => {
            json!({ "path": "/tmp/demo.txt" })
        }
        "host-save-port" => json!({ "port": 49020 }),
        "host-onboarding-copy-template" => json!({ "copied": true }),
        "host-save-pwd" => json!({ "password": "StrongPassword123!" }),
        "host-approval-trust" => json!({ "password": "StrongPassword123!", "passwordVerified": true }),
        "host-paired-trust" => json!({ "id": "auth-dev-1", "password": "StrongPassword123!" }),
        "host-paired-toggle" | "host-paired-revoke" | "host-trusted-revoke" => {
            json!({ "id": "auth-dev-1" })
        }
        "host-settings-cmd" | "host-settings-action" | "host-device-cmd" => {
            json!({ "cmd": "refresh" })
        }
        "settings-scope" => json!({ "scope": "host" }),
        "settings-tab" => json!({ "tab": "stream" }),
        "host-tab" => json!({ "tab": "devices" }),
        "set-theme" | "appearance" => {
            json!({ "theme": "dark", "transparent": true, "reducedMotion": false })
        }
        _ => json!({}),
    }
}

fn make_payload_for_cmd(cmd: &str) -> Value {
    match cmd {
        "set-bitrate" => json!({ "val": 35000 }),
        "capture-output" | "remove-virtual" | "remove-vdd" => {
            json!({ "val": "000000000000000000000000000000000000000000000000000000000000000a" })
        }
        "create-virtual" | "create-vdd" => json!({ "fps": 144 }),
        "toggle-device" | "remove-device" => json!({ "id": "auth-dev-1" }),
        _ => json!({}),
    }
}

fn make_payload_for_ios_cmd(cmd: &str, dev_id: &str) -> Value {
    match cmd {
        "selectHost" | "removeComputer" => json!({ "id": dev_id }),
        "addManual" => json!({ "name": "iPad Target", "address": "fd00::1", "port": "48989" }),
        "setRemark" => json!({ "id": dev_id, "remark": "客厅 Mac" }),
        "submitAccessPassword" | "submitAccessPasswordWithRemember" => {
            json!({ "password": "StrongPassword123!" })
        }
        "setPref" => json!({ "key": "fps", "value": 120 }),
        "openExternalUrl" => json!({ "url": "https://piulink.atipiu.org/docs" }),
        "connectByRemoteCode" => json!({ "code": "123 456 789", "password": "secret" }),
        _ => json!({}),
    }
}

fn seed_controller(ctrl: &mut AppleAppController) -> (String, String) {
    let add_res = ctrl.dispatch_mac_action(
        "save-new",
        &json!({ "name": "Seed Mac", "address": "192.168.1.10", "port": "48989" }),
    );
    assert!(add_res.ok);
    let dev_id = ctrl.state.selected_device_id.clone().unwrap();
    let mac_res = ctrl.dispatch_mac_action("save-wake-mac", &json!({ "mac": "11:22:33:44:55:66" }));
    assert!(mac_res.ok);
    let route_res = ctrl.dispatch_mac_action(
        "route-add",
        &json!({ "label": "Tailscale", "address": "100.64.0.10:48989", "useP2p": false }),
    );
    assert!(route_res.ok);
    let route_id = ctrl.state.devices[0].routes[0].id.clone();
    ctrl.state.discovered.push(DiscoveredHost {
        name: "LAN Mac Studio".into(),
        address: "192.168.1.88:48989".into(),
    });
    ctrl.state.displays.push(DisplayOption {
        id: "display-1".into(),
        label: "Built-in Retina".into(),
        selected: false,
    });
    ctrl.state.host_settings.authorized_devices.push(AuthorizedDevice {
        id: "auth-dev-1".into(),
        key: "auth-dev-1".into(),
        kind: "paired".into(),
        paired_id: "auth-dev-1".into(),
        fingerprint: "fp-auth-dev-1".into(),
        cert_fingerprint: String::new(),
        name: "iPhone 16 Pro".into(),
        enabled: true,
        trusted: true,
    });
    ctrl.state.host_settings.pending_approval = Some(PendingApproval {
        id: "req-1".into(),
        device_name: "iPad Pro".into(),
    });
    (dev_id, route_id)
}

#[test]
fn device_display_and_reset_preserve_global_settings() {
    let mut controller = AppleAppController::new(false);
    let (dev_id, _) = seed_controller(&mut controller);
    controller.state.stream.display_id = "global".into();
    assert!(controller.dispatch_mac_action("select-display", &serde_json::json!({"id":"secondary"})).ok);
    assert_eq!(controller.state.devices.iter().find(|d| d.id == dev_id).unwrap().stream_override.as_ref().unwrap_or(&controller.state.stream).display_id, "secondary");
    assert_eq!(controller.state.stream.display_id, "global");
    assert!(!controller.dispatch_mac_action("reset-host-settings", &serde_json::json!({"scope":"unknown"})).ok);
    assert!(controller.dispatch_mac_action("reset-host-settings", &serde_json::json!({"scope":&dev_id})).ok);
    assert!(controller.state.devices.iter().find(|d| d.id == dev_id).unwrap().stream_override.is_none());
    assert_eq!(controller.state.devices.iter().find(|d| d.id == dev_id).unwrap().stream_override.as_ref().unwrap_or(&controller.state.stream).display_id, "global");
}

#[test]
fn every_macos_html_button_and_cmd_is_handled_and_succeeds() {
    let html_path = repo_root().join("engines/rust/apple-app/src/MatteWorkspace.html");
    let html = std::fs::read_to_string(&html_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", html_path.display()));

    let mut actions = extract_quoted_tokens(&html, "data-action=\"", '"');
    actions.extend(extract_quoted_tokens(&html, "withAction('", '\''));
    actions.extend(extract_quoted_tokens(&html, "withAction(\"", '"'));
    assert!(
        actions.len() >= 70,
        "expected >= 70 macOS buttons in MatteWorkspace.html, found {}",
        actions.len()
    );

    let mut cmds = extract_quoted_tokens(&html, "data-cmd=\"", '"');
    cmds.extend(extract_quoted_tokens(&html, "data-host-toggle=\"", '"'));
    assert!(
        cmds.len() >= 25,
        "expected >= 25 macOS live/host cmds in MatteWorkspace.html, found {}",
        cmds.len()
    );

    for action in &actions {
        let mut ctrl = AppleAppController::new(false);
        let (dev_id, route_id) = seed_controller(&mut ctrl);
        ctrl.state.host_settings.has_password = true;
        ctrl.state.host_settings.password_enabled = true;
        ctrl.state.host_settings.password_hash_set = true;
        let payload = make_payload_for_mac_action(action, &dev_id, &route_id);
        let res = ctrl.dispatch_mac_action(action, &payload);
        assert!(
            res.ok,
            "macOS button `{action}` failed with payload {payload}: {}",
            res.message
        );
    }

    for cmd in &cmds {
        let mut ctrl = AppleAppController::new(false);
        seed_controller(&mut ctrl);
        ctrl.state.host_settings.has_password = true;
        ctrl.state.host_settings.password_enabled = true;
        ctrl.state.host_settings.password_hash_set = true;
        let payload = make_payload_for_cmd(cmd);
        let res = ctrl.dispatch_live_or_host_cmd(cmd, &payload);
        if cmd == "reset-tcc-permissions"
            && (cfg!(not(target_os = "macos"))
                || std::env::var("PIULINK_MAC_REAL_HOST").as_deref() != Ok("1"))
        {
            assert!(
                !res.ok && res.message.contains("TCC"),
                "expected reset-tcc-permissions rejection without active macOS host runtime, got ok={} msg={}",
                res.ok,
                res.message
            );
            continue;
        }
        if cmd == "toggle-mic" {
            assert!(
                !res.ok
                    && ctrl.state.live_stream.mic_state == "off"
                    && res.message.contains("连接远程主机"),
                "expected toggle-mic to require an active stream, got ok={} state={} msg={}",
                res.ok,
                ctrl.state.live_stream.mic_state,
                res.message
            );
            ctrl.state.live_stream.active = true;
            let on_res = ctrl.dispatch_live_or_host_cmd(cmd, &payload);
            assert!(
                on_res.ok && ctrl.state.live_stream.mic_state == "on",
                "expected toggle-mic to turn on when stream is active, got ok={} state={} msg={}",
                on_res.ok,
                ctrl.state.live_stream.mic_state,
                on_res.message
            );
            let off_res = ctrl.dispatch_live_or_host_cmd(cmd, &payload);
            assert!(
                off_res.ok && ctrl.state.live_stream.mic_state == "off",
                "expected toggle-mic to turn off cleanly, got ok={} state={} msg={}",
                off_res.ok,
                ctrl.state.live_stream.mic_state,
                off_res.message
            );
            continue;
        }
        assert!(
            res.ok,
            "macOS cmd `{cmd}` failed with payload {payload}: {}",
            res.message
        );
    }
}

#[test]
fn every_ios_matte_command_is_handled_and_succeeds() {
    let inc_path = repo_root().join("apps/ios-client/PLMatteWebActions.inc");
    let inc = std::fs::read_to_string(&inc_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", inc_path.display()));

    let ios_cmds = extract_quoted_tokens(&inc, "command isEqualToString:@\"", '"');
    assert!(
        ios_cmds.len() >= 25,
        "expected >= 25 iOS commands in PLMatteWebActions.inc, found {}",
        ios_cmds.len()
    );

    for cmd in &ios_cmds {
        let mut ctrl = AppleAppController::new(true);
        let (dev_id, _) = seed_controller(&mut ctrl);
        let payload = make_payload_for_ios_cmd(cmd, &dev_id);
        let res = ctrl.dispatch_ios_command(cmd, &payload);
        assert!(
            res.ok,
            "iOS command `{cmd}` failed with payload {payload}: {}",
            res.message
        );
    }
}

#[test]
fn c_abi_roundtrips_all_mac_and_ios_actions_and_state_json() {
    unsafe {
        let mac_handle = pl_apple_app_create(0);
        assert!(!mac_handle.is_null());

        let req = CString::new(
            r#"{"action":"save-new","name":"Mac Mini","address":"fd00::10","port":"48989"}"#,
        )
        .unwrap();
        let resp_ptr = pl_apple_app_dispatch_mac_json(mac_handle, req.as_ptr());
        assert!(!resp_ptr.is_null());
        let resp_str = CStr::from_ptr(resp_ptr).to_str().unwrap().to_owned();
        pl_apple_app_free_string(resp_ptr);
        let resp_val: Value = serde_json::from_str(&resp_str).unwrap();
        assert_eq!(resp_val["ok"], Value::Bool(true));

        let ssh_req = CString::new(r#"{"action":"ssh"}"#).unwrap();
        let ssh_ptr = pl_apple_app_dispatch_mac_json(mac_handle, ssh_req.as_ptr());
        let ssh_str = CStr::from_ptr(ssh_ptr).to_str().unwrap().to_owned();
        pl_apple_app_free_string(ssh_ptr);
        let ssh_val: Value = serde_json::from_str(&ssh_str).unwrap();
        assert_eq!(ssh_val["ok"], Value::Bool(true));
        assert_eq!(ssh_val["sshUrl"], Value::String("ssh://[fd00::10]".into()));

        let state_ptr = pl_apple_app_state_json(mac_handle);
        assert!(!state_ptr.is_null());
        let state_str = CStr::from_ptr(state_ptr).to_str().unwrap().to_owned();
        pl_apple_app_free_string(state_ptr);
        let state_val: Value = serde_json::from_str(&state_str).unwrap();
        assert_eq!(state_val["isIos"], Value::Bool(false));
        assert_eq!(state_val["devices"][0]["address"], Value::String("[fd00::10]:48989".into()));

        pl_apple_app_destroy(mac_handle);

        let ios_handle = pl_apple_app_create(1);
        assert!(!ios_handle.is_null());

        let ios_req = CString::new(r#"{"command":"requestOwnerApproval"}"#).unwrap();
        let ios_ptr = pl_apple_app_dispatch_ios_json(ios_handle, ios_req.as_ptr());
        let ios_str = CStr::from_ptr(ios_ptr).to_str().unwrap().to_owned();
        pl_apple_app_free_string(ios_ptr);
        let ios_val: Value = serde_json::from_str(&ios_str).unwrap();
        assert_eq!(ios_val["ok"], Value::Bool(true));

        let cancel_req = CString::new(r#"{"command":"cancelConnect"}"#).unwrap();
        let cancel_ptr = pl_apple_app_dispatch_ios_json(ios_handle, cancel_req.as_ptr());
        let cancel_str = CStr::from_ptr(cancel_ptr).to_str().unwrap().to_owned();
        pl_apple_app_free_string(cancel_ptr);
        let cancel_val: Value = serde_json::from_str(&cancel_str).unwrap();
        assert_eq!(cancel_val["ok"], Value::Bool(true));

        let ios_state_ptr = pl_apple_app_state_json(ios_handle);
        let ios_state_str = CStr::from_ptr(ios_state_ptr).to_str().unwrap().to_owned();
        pl_apple_app_free_string(ios_state_ptr);
        let ios_state: Value = serde_json::from_str(&ios_state_str).unwrap();
        assert_eq!(ios_state["isIos"], Value::Bool(true));
        assert_eq!(ios_state["awaitingAccess"], Value::Bool(false));

        pl_apple_app_destroy(ios_handle);
    }
}

#[test]
fn security_and_regression_invariants_hold() {
    let mut ctrl = AppleAppController::new(false);
    let (_, _) = seed_controller(&mut ctrl);

    // 0. Without a password, trust and P2P public direct must be rejected.
    ctrl.state.host_settings.has_password = false;
    assert!(!ctrl.dispatch_mac_action("host-approval-trust", &json!({ "passwordVerified": true })).ok);
    assert!(!ctrl.dispatch_mac_action("host-invite-enable", &json!({})).ok);
    assert!(!ctrl.dispatch_live_or_host_cmd("toggle-public-direct", &json!({ "flag": true })).ok);

    // 1. Trust approval must require password verification when host has a password.
    assert!(ctrl.dispatch_mac_action("host-save-pwd", &json!({ "password": "Password123" })).ok);
    let unverified = ctrl.dispatch_mac_action("host-approval-trust", &json!({}));
    assert!(!unverified.ok);
    assert!(unverified.requires_password_verification);
    assert!(ctrl.state.host_settings.pending_approval.is_some());

    let verified = ctrl.dispatch_mac_action(
        "host-approval-trust",
        &json!({ "passwordVerified": true }),
    );
    assert!(verified.ok);
    assert!(ctrl.state.host_settings.pending_approval.is_none());

    // 2. Host port bounds: reject 1024..=1028 and 48011..=48013 and HTTPS/RTSP collisions.
    for bad in [0u64, 1024, 1028, 48011, 48012, 48013, 48016, 47990, 65515] {
        let r = ctrl.dispatch_mac_action("host-save-port", &json!({ "port": bad }));
        assert!(!r.ok, "port {bad} should have been rejected");
    }
    assert!(ctrl.dispatch_mac_action("host-save-port", &json!({ "port": 1029 })).ok);
    assert!(ctrl.dispatch_mac_action("host-save-port", &json!({ "port": 48989 })).ok);

    // 3. Live mode parsing supports uppercase 'X' and rejects zero/out-of-range.
    assert!(ctrl
        .dispatch_mac_action("live-apply-mode", &json!({ "mode": "2560X1440@120" }))
        .ok);
    assert_eq!(ctrl.state.live_stream.current_width, 2560);
    assert_eq!(ctrl.state.live_stream.current_height, 1440);
    assert_eq!(ctrl.state.live_stream.current_fps, 120);
    assert!(!ctrl
        .dispatch_mac_action("live-apply-mode", &json!({ "mode": "0x0@0" }))
        .ok);

    // 4. Virtual display supports 144Hz & 240Hz and rejects 241Hz.
    assert!(ctrl.dispatch_live_or_host_cmd("create-virtual", &json!({ "fps": 144 })).ok);
    assert!(ctrl.dispatch_live_or_host_cmd("create-virtual", &json!({ "fps": 240 })).ok);
    assert!(!ctrl.dispatch_live_or_host_cmd("create-virtual", &json!({ "fps": 241 })).ok);

    // 5. Revoking trust by fingerprint (as MatteWorkspace.html sends) preserves pairing.
    assert!(ctrl
        .dispatch_mac_action("host-trusted-revoke", &json!({ "id": "fp-auth-dev-1" }))
        .ok);
    assert_eq!(ctrl.state.host_settings.authorized_devices.len(), 1);
    assert!(!ctrl.state.host_settings.authorized_devices[0].trusted);
    assert!(ctrl.state.host_trusted.trusted.is_empty());

    // 5b. Virtual display ID allocation never collides after removal, and hex/decimal remove both work.
    assert!(ctrl.dispatch_live_or_host_cmd("remove-vdd", &json!({ "val": "10" })).ok);
    assert!(ctrl.dispatch_live_or_host_cmd("create-virtual", &json!({ "fps": 120 })).ok);
    let ids: Vec<u32> = ctrl.state.host_settings.virtual_displays.iter().map(|v| v.id).collect();
    assert_eq!(ids, vec![11, 12]);
    assert!(ctrl.dispatch_live_or_host_cmd("remove-virtual", &json!({ "val": format!("{:064x}", 11) })).ok);
    assert_eq!(ctrl.state.host_settings.virtual_displays.iter().map(|v| v.id).collect::<Vec<_>>(), vec![12]);
    assert_eq!(ctrl.state.live_stream.outputs.len(), 1);

    // 5c. save-settings persists all stream fields & save-custom-port rejects invalid enabled string.
    assert!(ctrl.dispatch_mac_action("save-settings", &json!({
        "draft": {
            "resolution": "2560x1440",
            "fps": 120,
            "bitrate": 45000,
            "bitrateMode": "quality",
            "hostGamepad": "ds5",
            "hostMicrophone": "wasapi",
            "hdr": true,
            "sharedRust": false
        }
    })).ok);
    assert_eq!(ctrl.state.stream.resolution, "2560x1440");
    assert_eq!(ctrl.state.stream.fps, "120");
    assert_eq!(ctrl.state.stream.bitrate, 45000);
    assert_eq!(ctrl.state.stream.bitrate_mode, "quality");
    assert_eq!(ctrl.state.stream.host_gamepad, "ds5");
    assert_eq!(ctrl.state.stream.host_microphone, "wasapi");
    assert!(ctrl.state.stream.hdr);
    assert!(!ctrl.state.stream.shared_rust);
    assert!(!ctrl.dispatch_mac_action("save-custom-port", &json!({ "enabled": true, "port": "abc" })).ok);

    // 5d. host-invite-disable keeps P2P invite always-on when password is set; user reducedMotion survives system toggle.
    assert!(ctrl.dispatch_mac_action("host-invite-enable", &json!({})).ok);
    assert!(ctrl.state.host_settings.invite_link.is_some());
    assert!(ctrl.dispatch_mac_action("host-invite-disable", &json!({})).ok);
    assert!(ctrl.state.host_settings.invite_link.is_some());
    assert!(ctrl.state.host_settings.invite_enabled);
    assert!(ctrl.dispatch_mac_action("appearance", &json!({ "key": "reducedMotion", "value": true })).ok);
    assert!(ctrl.dispatch_mac_action("appearance", &json!({ "key": "systemReducedMotion", "value": false })).ok);
    assert!(ctrl.state.reduced_motion);

    // 5e. format_ssh_url rejects invite links & expanded IPv6 loopback; save-remark updates display name.
    assert!(AppleAppController::format_ssh_url("https://atipiu.org/piulink/join#abc").is_none());
    assert!(AppleAppController::format_ssh_url("0:0:0:0:0:0:0:1").is_none());
    assert!(ctrl.dispatch_mac_action("save-remark", &json!({ "remark": "我的工作站" })).ok);
    assert_eq!(ctrl.state.selected.as_ref().unwrap().name, "我的工作站");
    assert!(ctrl.dispatch_mac_action("save-remark", &json!({ "remark": "" })).ok);
    assert_eq!(ctrl.state.selected.as_ref().unwrap().name, "Seed Mac");

    // 5f. iOS removeComputer syncs selected projection cleanly.
    let mut ios = AppleAppController::new(true);
    let (ios_dev_id, _) = seed_controller(&mut ios);
    assert!(ios.dispatch_ios_command("removeComputer", &json!({ "id": ios_dev_id })).ok);
    assert!(ios.state.selected.is_none());

    // 6. Wake sets both status and toast and closes context menu.
    assert!(ctrl.dispatch_mac_action("menu", &json!({ "x": 100, "y": 100 })).ok);
    assert!(ctrl.state.menu.is_some());
    let wake_res = ctrl.dispatch_mac_action("wake", &json!({}));
    assert!(wake_res.ok);
    assert!(ctrl.state.menu.is_none());
    assert!(ctrl.state.toast.as_deref().unwrap_or("").contains("唤醒包"));

    // 7. iOS openExternalUrl rejects javascript:/file:// schemes.
    assert!(!ctrl
        .dispatch_ios_command("openExternalUrl", &json!({ "url": "javascript:alert(1)" }))
        .ok);
    assert!(!ctrl
        .dispatch_ios_command("openExternalUrl", &json!({ "url": "file:///etc/passwd" }))
        .ok);

    // 8. Round 13 invariants: community links, displayScalePercent allowlist, open-updates,
    //    password validation (char count, whitespace, empty), empty ID rejection, prefixed IDs,
    //    host disconnect-stream isolation, and blank route label rejection.
    let gh = ctrl.dispatch_mac_action("link", &json!({ "index": 0 }));
    assert_eq!(gh.external_url.as_deref(), Some("https://github.com/ATIpiu/PiuLink-Community"));
    let qq = ctrl.dispatch_mac_action("link", &json!({ "index": 1 }));
    assert_eq!(qq.external_url.as_deref(), Some("https://blog.atipiu.org/community/"));
    let bili = ctrl.dispatch_mac_action("link", &json!({ "index": 4 }));
    assert_eq!(bili.external_url.as_deref(), Some("https://space.bilibili.com/113593166"));
    assert!(ctrl.dispatch_mac_action("open-updates", &json!({})).ok);
    assert_eq!(ctrl.state.modal.as_deref(), Some("settings"));
    assert_eq!(ctrl.state.settings_tab, "updates");

    assert!(ctrl
        .dispatch_mac_action("save-settings", &json!({ "draft": { "displayScalePercent": 0 } }))
        .ok);
    assert_eq!(ctrl.state.stream.display_scale_percent, 0);
    assert!(ctrl
        .dispatch_mac_action("save-settings", &json!({ "draft": { "displayScalePercent": 400 } }))
        .ok);
    assert_eq!(ctrl.state.stream.display_scale_percent, 400);
    assert!(ctrl
        .dispatch_mac_action("save-settings", &json!({ "draft": { "displayScalePercent": 99 } }))
        .ok);
    assert_eq!(ctrl.state.stream.display_scale_percent, 400);

    assert!(!ctrl.dispatch_mac_action("host-save-pwd", &json!({ "password": "" })).ok);
    assert!(!ctrl.dispatch_mac_action("host-save-pwd", &json!({ "password": "        " })).ok);
    assert!(!ctrl.dispatch_mac_action("host-save-pwd", &json!({ "password": "abc\n12345" })).ok);
    assert!(!ctrl.dispatch_mac_action("host-save-pwd", &json!({ "password": "密码只有五" })).ok);
    assert!(ctrl.dispatch_mac_action("host-save-pwd", &json!({ "password": "密码长度刚刚八位" })).ok);
    assert!(!ctrl.dispatch_live_or_host_cmd("set-password", &json!({ "val": "" })).ok);
    assert!(!ctrl.dispatch_live_or_host_cmd("remove-device", &json!({ "id": "" })).ok);
    assert!(ctrl
        .dispatch_mac_action("route-add", &json!({ "label": "   ", "address": "10.0.0.1:48989" }))
        .ok);
    assert_eq!(ctrl.state.devices[0].routes.last().unwrap().label, "备用线路");
    assert!(!ctrl
        .dispatch_mac_action(
            "route-add",
            &json!({ "label": "BadP2P", "address": "10.0.0.1:48989", "useP2p": true })
        )
        .ok);

    // host-settings-action disconnect-stream clears host session, not client liveStream.
    ctrl.state.live_stream.active = true;
    ctrl.state.host_settings.active_session_peer = Some("client-1".into());
    assert!(ctrl
        .dispatch_mac_action("host-settings-action", &json!({ "cmd": "disconnect-stream" }))
        .ok);
    assert!(ctrl.state.live_stream.active);
    assert!(ctrl.state.host_settings.active_session_peer.is_none());

    // Prefixed device IDs ("paired:...") work cleanly for toggle/remove.
    ctrl.state.host_settings.authorized_devices.push(AuthorizedDevice {
        id: "dev-prefixed".into(),
        key: "paired:dev-prefixed".into(),
        kind: "paired".into(),
        paired_id: "dev-prefixed".into(),
        fingerprint: "fp-prefixed".into(),
        cert_fingerprint: String::new(),
        name: "iPad Air".into(),
        enabled: true,
        trusted: false,
    });
    assert!(ctrl
        .dispatch_live_or_host_cmd("toggle-device", &json!({ "id": "paired:dev-prefixed" }))
        .ok);
    assert!(ctrl
        .dispatch_live_or_host_cmd("remove-device", &json!({ "id": "paired:dev-prefixed" }))
        .ok);
}

#[test]
fn embedded_macos_matte_html_contains_all_canonical_icons_and_theme() {
    let icons = piulink_apple_app::markup::build_canonical_icons();
    assert!(
        icons.len() >= 45,
        "expected >= 45 canonical SVG icons, got {}",
        icons.len()
    );
    for required in ["Mark", "Star", "Monitor", "Settings2", "QrCode", "Shield", "Terminal", "Power"] {
        assert!(
            icons.contains_key(required),
            "missing canonical icon `{required}`"
        );
    }

    let html = piulink_apple_app::markup::build_macos_matte_html().unwrap();
    assert!(!html.contains("/* PIULINK_CANONICAL_THEME */"));
    assert!(!html.contains("/* PIULINK_CANONICAL_ICONS */"));
    assert!(html.len() > 120_000, "unexpectedly small Matte HTML: {}", html.len());
    // Verify 1:1 UI animations, dark solid system theme, popover z-index, and reduced-motion parity.
    for token in [
        "@keyframes p-matte-spin",
        "@keyframes pl-modal-backdrop-in",
        "@keyframes pl-sheet-slide-up",
        "@keyframes pl-toast-in",
        "@media (prefers-reduced-motion: reduce)",
        "#piulink-demo[data-piu-theme=\"system\"]",
        "connecting ? 'p-spinner' : ''",
    ] {
        assert!(html.contains(token), "missing 1:1 UI animation/parity rule: {token}");
    }

    // Verify Rust AppleAppState emits all 40 top-level JSON keys consumed by MatteWorkspace.html.
    let mut ctrl = AppleAppController::new(false);
    seed_controller(&mut ctrl);
    let val: Value = serde_json::to_value(&ctrl.state).unwrap();
    for key in [
        "selected", "devices", "busy", "connecting", "status", "error", "toast", "modal",
        "activeView", "menu", "settingsScope", "settingsTab", "hostTab", "formError", "inputAddress",
        "inputRevision", "discovered", "history", "prompt", "routes", "displays",
        "appsVerified", "appsError", "apps", "version", "appStore", "theme", "transparent",
        "reducedMotion", "isMac", "machineName", "defaultPort", "customPort",
        "diagnosticsSummary", "logsText", "updates", "liveStream", "hostSummary",
        "hostTrusted", "hostSettings", "stream",
    ] {
        assert!(val.get(key).is_some(), "AppleAppState missing top-level Matte key `{key}`");
    }
    assert_eq!(val["isMac"], Value::Bool(true));
    assert_eq!(val["activeView"], Value::String("home".into()));
    assert!(val["selected"].is_object());
}

#[test]
fn plan_b_ide_glass_tokens_cockpit_and_toast_invariants_hold() {
    let html = piulink_apple_app::markup::build_macos_matte_html().unwrap();

    // 1. Plan B L0-L4 Mist-Teal IDE glass elevation & semantic color tokens
    for token in [
        "#0E151B",
        "#16222B",
        "#1C2A33",
        "rgba(22, 34, 43, 0.78)",
        "--pl-l1-blur: 32px",
        "rgba(255, 255, 255, 0.14)",
        "rgba(255, 255, 255, 0.72)",
        "#234B53",
        "rgba(22, 34, 43, 0.86)",
        "--pl-l2-blur: 36px",
        "rgba(28, 42, 51, 0.90)",
        "--pl-l3-blur: 28px",
        "rgba(14, 21, 27, 0.78)",
        "--pl-l4-blur: 20px",
        "#8EC5D0",
        "#0F1C22",
        "#F1F5F9",
        "#B8CBD9",
        "#4ADE80",
        "#FBBF24",
        "#F87171",
        "p-stream-quick-dock",
        "p-stream-bento-card",
        "p-stream-exit-pill",
    ] {
        assert!(html.contains(token), "missing Plan B token `{token}`");
    }

    // 2. Preserved V6.6 desktop cockpit, responsive breakpoints, unified update wording,
    //    and 2.2s top toast pill invariants.
    for required in [
        "关于 PiuLink · 开源与交流",
        "开源与社区反馈",
        "PiuLink 默认端口为 ",
        "导出诊断包",
        "p-modal-drawer",
        "@media (max-width: 920px)",
        "统一整包更新",
        "VideoToolbox 硬件编码",
        "局域网与 P2P 邀请通道",
        "上传脱敏诊断摘要",
        "},2200)",
    ] {
        assert!(html.contains(required), "missing Plan B layout/UX requirement `{required}`");
    }
    for forbidden in ["高级控制台", "Bento 毛玻璃驾驶舱", "Companion 48011"] {
        assert!(
            !html.contains(forbidden),
            "1:1 mockup forbids legacy/developer string `{forbidden}`"
        );
    }

    // 3. Default theme is Dark IDE Mist-Teal Glass, and seamless in-window Home <-> Host Cockpit
    let mut ctrl = AppleAppController::new(false);
    assert_eq!(ctrl.state.theme, "dark");
    seed_controller(&mut ctrl);
    assert_eq!(ctrl.state.active_view, "home");

    assert!(ctrl.dispatch_mac_action("host-settings", &json!({})).ok);
    assert_eq!(ctrl.state.active_view, "host");
    assert_eq!(ctrl.state.modal.as_deref(), Some("settings"));
    assert_eq!(ctrl.state.settings_scope, "host");

    assert!(ctrl.dispatch_mac_action("home-view", &json!({})).ok);
    assert_eq!(ctrl.state.active_view, "home");
    assert!(ctrl.state.modal.is_none());

    assert!(ctrl.dispatch_mac_action("settings", &json!({})).ok);
    assert_eq!(ctrl.state.active_view, "settings");
    assert_eq!(ctrl.state.settings_scope, "client");

    assert!(ctrl.dispatch_mac_action("live-drawer", &json!({})).ok);
    assert_eq!(ctrl.state.modal.as_deref(), Some("live-stream"));
    let hot = ctrl.dispatch_mac_action("live-apply-mode", &json!({ "mode": "2560x1440@120" }));
    assert!(hot.ok);
    assert_eq!(ctrl.state.modal.as_deref(), Some("live-stream"));
    assert!(ctrl.state.toast.as_deref().unwrap_or("").contains("2560x1440"));
}

#[cfg(target_os = "macos")]
#[test]
fn real_jsc_clicks_every_matte_button_and_dispatches_to_rust() {
    let jsc = std::path::Path::new(
        "/System/Library/Frameworks/JavaScriptCore.framework/Versions/A/Helpers/jsc",
    );
    if !jsc.exists() {
        return;
    }

    let html = piulink_apple_app::markup::build_macos_matte_html().unwrap();
    let mut js = String::new();
    let mut rest = html.as_str();
    while let Some(open) = rest.find("<script") {
        let after_open = &rest[open + "<script".len()..];
        let Some(tag_end) = after_open.find('>') else {
            break;
        };
        let body = &after_open[tag_end + 1..];
        let Some(close) = body.find("</script>") else {
            break;
        };
        js.push_str(&body[..close]);
        js.push('\n');
        rest = &body[close + "</script>".len()..];
    }
    assert!(!js.is_empty(), "missing <script> in macOS matte HTML");

    let mut actions = extract_quoted_tokens(&html, "data-action=\"", '"');
    actions.extend(extract_quoted_tokens(&html, "withAction('", '\''));
    actions.extend(extract_quoted_tokens(&html, "withAction(\"", '"'));
    let cmds = extract_quoted_tokens(&html, "data-cmd=\"", '"');
    let host_toggles = extract_quoted_tokens(&html, "data-host-toggle=\"", '"');

    let actions_json = serde_json::to_string(&actions.into_iter().collect::<Vec<_>>()).unwrap();
    let cmds_json = serde_json::to_string(&cmds.into_iter().collect::<Vec<_>>()).unwrap();
    let toggles_json = serde_json::to_string(&host_toggles.into_iter().collect::<Vec<_>>()).unwrap();

    // Serialize a REAL Rust controller state snapshot via the C ABI and render it in jsc!
    let real_state_json = unsafe {
        let app = pl_apple_app_create(0);
        let seed = CString::new(
            r#"{"action":"save-new","name":"Mac Studio","address":"192.168.1.50","port":"48989"}"#,
        )
        .unwrap();
        pl_apple_app_free_string(pl_apple_app_dispatch_mac_json(app, seed.as_ptr()));
        let ptr = pl_apple_app_state_json(app);
        let s = CStr::from_ptr(ptr).to_str().unwrap().to_owned();
        pl_apple_app_free_string(ptr);
        pl_apple_app_destroy(app);
        s
    };

    let runner = format!(
        r##"
const emitted = [];
const listeners = {{ document: {{}}, window: {{}} }};
class FakeClassList {{
  constructor() {{ this.set = new Set(); }}
  add(...xs) {{ xs.forEach(x => this.set.add(x)); }}
  remove(...xs) {{ xs.forEach(x => this.set.delete(x)); }}
  toggle(x, f) {{ if (f === undefined) {{ if (this.set.has(x)) this.set.delete(x); else this.set.add(x); }} else if (f) this.set.add(x); else this.set.delete(x); }}
  contains(x) {{ return this.set.has(x); }}
}}
class FakeElement {{
  constructor(tag, id="", attrs={{}}) {{
    this.tagName = tag.toUpperCase(); this.id = id; this.dataset = {{}}; this.attrs = {{ ...attrs }};
    for (const [k, v] of Object.entries(attrs)) {{
      if (k.startsWith("data-")) this.dataset[k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())] = v;
    }}
    this.classList = new FakeClassList();
    this.style = {{ setProperty() {{}}, removeProperty() {{}} }};
    this._innerHTML = ""; this.textContent = ""; this.value = "192.168.1.50";
    this.checked = false; this.disabled = false; this.children = []; this.parentElement = null;
    this.scrollTop = 0; this.scrollLeft = 0; this.selectionStart = 0; this.selectionEnd = 0;
  }}
  set innerHTML(v) {{ this._innerHTML = String(v); }}
  get innerHTML() {{ return this._innerHTML; }}
  addEventListener() {{}}
  setAttribute(k, v) {{ this.attrs[k] = String(v); if (k.startsWith("data-")) this.dataset[k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())] = String(v); }}
  getAttribute(k) {{ return this.attrs[k] ?? null; }}
  removeAttribute(k) {{ delete this.attrs[k]; }}
  contains(o) {{ return o === this; }}
  matches() {{ return false; }}
  focus() {{}} blur() {{}} select() {{}} setSelectionRange() {{}} scrollIntoView() {{}} remove() {{}}
  appendChild(c) {{ this.children.push(c); c.parentElement = this; return c; }}
  querySelector(sel) {{ return sel.startsWith("#") ? getById(sel.slice(1)) : new FakeElement("input"); }}
  querySelectorAll() {{ return []; }}
  closest(sel) {{
    if (sel.includes("[data-action]") && this.dataset.action) return this;
    if (sel.includes("[data-cmd]") && this.dataset.cmd) return this;
    if (sel.includes("[data-host-toggle]") && this.dataset.hostToggle) return this;
    if (sel === "button" && this.tagName === "BUTTON") return this;
    return this.parentElement ? this.parentElement.closest(sel) : null;
  }}
  getBoundingClientRect() {{ return {{ x: 0, y: 0, width: 100, height: 40 }}; }}
}}
const byId = new Map();
function getById(id) {{ if (!byId.has(id)) byId.set(id, new FakeElement("div", id)); return byId.get(id); }}
globalThis.window = globalThis;
window.webkit = {{ messageHandlers: {{ piulink: {{ postMessage(m) {{ emitted.push(m); }} }} }} }};
window.matchMedia = () => ({{ matches: false, addEventListener() {{}}, removeEventListener() {{}} }});
window.requestAnimationFrame = fn => {{ try {{ fn(0); }} catch (e) {{}} return 1; }};
window.cancelAnimationFrame = () => {{}};
window.setTimeout = () => 1; window.clearTimeout = () => {{}};
window.setInterval = () => 1; window.clearInterval = () => {{}};
window.addEventListener = (ev, fn) => {{ (listeners.window[ev] ||= []).push(fn); }};
window.navigator = {{ clipboard: {{ readText: async () => "192.168.1.9:48989", writeText: async () => {{}} }}, userAgent: "Mac" }};
window.getComputedStyle = () => ({{ fontFamily: "system-ui", backgroundColor: "transparent", backdropFilter: "none" }});
window.URL = {{ createObjectURL: () => "blob:1", revokeObjectURL: () => {{}} }};
globalThis.document = {{
  documentElement: new FakeElement("html"), body: new FakeElement("body"), activeElement: null,
  getElementById: getById,
  querySelector(sel) {{ return sel.startsWith("#") ? getById(sel.slice(1)) : new FakeElement("div"); }},
  querySelectorAll() {{ return []; }},
  createElement(tag) {{ return new FakeElement(tag); }},
  addEventListener(ev, fn) {{ (listeners.document[ev] ||= []).push(fn); }}
}};
{js}
window.PiuLinkRender({real_state_json});
window.PiuLinkRender({{
  theme: "dark", transparent: true, reducedMotion: false, busy: false, status: "就绪",
  defaultPort: 48989, customPort: null, selectedId: "dev-1",
  devices: [{{
    id: "dev-1", name: "Mac Studio", remark: "主力", address: "192.168.1.50:48989",
    favorite: true, paired: true, online: true, wakeMac: "AA:BB:CC:DD:EE:FF",
    canSsh: true, canWake: true, canTransfer: true, hasRoutes: true,
    routes: [{{ id: "r1", label: "局域网", address: "192.168.1.50:48989", preferred: true, useP2p: false }}],
    history: [{{ address: "192.168.1.50:48989", connectedAt: "2026-12-12 10:00" }}],
    apps: [{{ id: 1, name: "Desktop", running: false }}]
  }}],
  liveStream: {{
    active: true, available: true, busy: false, muted: false, micState: "off",
    hud: false, localCursor: true, compact: false, fullscreen: false,
    autoBitrate: true, bitrateKbps: 20000, ceilingKbps: 50000,
    currentWidth: 2560, currentHeight: 1440, currentFps: 120,
    resolutions: ["1920x1080", "2560x1440"], fpsOptions: [60, 120, 144],
    canCreateVirtualDisplay: true, windowsSuperScreen: false,
    outputs: [{{ key: "disp-1", name: "Studio Display", active: true, virtual: false, capture: true, captureAllowed: true, removeAllowed: false }}],
    telemetry: {{ fps: 120, renderedFps: 120, receivedMbps: 18.4, lossPercent: 0, rttMs: 2.1 }}
  }},
  host: {{
    installed: true, running: true, port: 48989, hasPassword: true, passwordEnabled: true,
    inviteActive: true, inviteLink: "https://atipiu.org/piulink/join#test",
    addresses: ["192.168.1.50:48989"],
    pendingApproval: {{ id: "req-1", deviceName: "iPhone 16 Pro", fingerprint: "abc123" }},
    authorizedDevices: [{{ id: "auth-1", name: "iPhone 16 Pro", enabled: true, trusted: true }}],
    inputAccessAllowed: true, screenAccessAllowed: true
  }},
  hostSettings: {{
    available: true, running: true, port: 48989, autoStart: true, silentStart: false,
    publicDirect: false, sessionGuardian: true, openSshEnabled: true,
    hasPassword: true, passwordEnabled: true,
    devices: [{{ id: "auth-1", name: "iPhone 16 Pro", enabled: true, trusted: true }}]
  }},
  settings: {{ width: 1920, height: 1080, fps: 120, bitrateKbps: 20000, autoBitrate: true, codec: "hevc" }},
  logs: "PiuLink ready.\n",
  updates: {{ currentVersion: "0.2.296", latestVersion: "0.2.296", status: "已是最新" }},
  diagnostics: {{ summary: "一切正常" }}
}});
recordRemoteCodeHistory("123456789", "Office Mac");
recordRemoteCodeHistory("987654321", "Studio Mac");
let clickErrors = [];
for (const act of {actions_json}) {{
  const btn = new FakeElement("button", "", {{
    "data-action": act, "data-id": "dev-1", "data-route-id": "r1", "data-tab": "stream",
    "data-scope": "host", "data-theme": "dark", "data-cmd": "toggle-hud",
    "data-val": "20000", "data-mode": "2560x1440@120", "data-app-id": "1",
    "data-display-id": "disp-1", "data-address": "192.168.1.50:48989", "data-index": "0"
  }});
  const ev = {{ target: btn, preventDefault() {{}}, stopPropagation() {{}} }};
  for (const fn of (listeners.document["click"] || [])) {{
    try {{ fn(ev); }} catch (e) {{ clickErrors.push(act + ": " + String(e)); }}
  }}
}}
for (const cmd of {cmds_json}) {{
  const btn = new FakeElement("button", "", {{ "data-action": "live-cmd", "data-cmd": cmd, "data-val": "20000", "data-id": "auth-1" }});
  const ev = {{ target: btn, preventDefault() {{}}, stopPropagation() {{}} }};
  for (const fn of (listeners.document["click"] || [])) {{
    try {{ fn(ev); }} catch (e) {{ clickErrors.push("cmd:" + cmd + ": " + String(e)); }}
  }}
}}
for (const t of {toggles_json}) {{
  const btn = new FakeElement("button", "", {{ "data-host-toggle": t }});
  const ev = {{ target: btn, preventDefault() {{}}, stopPropagation() {{}} }};
  for (const fn of (listeners.document["click"] || [])) {{
    try {{ fn(ev); }} catch (e) {{ clickErrors.push("toggle:" + t + ": " + String(e)); }}
  }}
}}
print(JSON.stringify({{ clickErrors, emitted }}));
"##
    );

    let tmp_js = std::env::temp_dir().join(format!("piulink_jsc_e2e_{}.js", std::process::id()));
    std::fs::write(&tmp_js, runner).unwrap();
    let out = std::process::Command::new(jsc).arg(&tmp_js).output().unwrap();
    let _ = std::fs::remove_file(&tmp_js);
    assert!(
        out.status.success(),
        "jsc exited with {:?}: stdout={} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: Value = serde_json::from_slice(&out.stdout).expect("invalid JSON from jsc");
    let click_errors = parsed["clickErrors"].as_array().unwrap();
    assert!(click_errors.is_empty(), "JS click errors: {click_errors:?}");
    let emitted = parsed["emitted"].as_array().unwrap();
    assert!(emitted.len() >= 50, "expected >= 50 emitted postMessages, got {}", emitted.len());

    // Now pipe EVERY emitted postMessage JSON straight into Rust's C ABI!
    unsafe {
        let app = pl_apple_app_create(0);
        let seed = CString::new(
            r#"{"action":"save-new","name":"Seed","address":"192.168.1.50","port":"48989"}"#,
        )
        .unwrap();
        let seed_resp = pl_apple_app_dispatch_mac_json(app, seed.as_ptr());
        pl_apple_app_free_string(seed_resp);

        for raw in emitted {
            let msg_str = raw.as_str().expect("postMessage must be JSON string");
            let c_msg = CString::new(msg_str).unwrap();
            let resp_ptr = pl_apple_app_dispatch_mac_json(app, c_msg.as_ptr());
            assert!(!resp_ptr.is_null());
            let resp_str = CStr::from_ptr(resp_ptr).to_str().unwrap().to_owned();
            pl_apple_app_free_string(resp_ptr);
            let resp_val: Value = serde_json::from_str(&resp_str).unwrap();
            let message = resp_val["message"].as_str().unwrap_or("");
            assert!(
                !message.contains("未知操作") && !message.contains("未知子命令"),
                "Rust rejected real JS postMessage `{msg_str}` as unknown: {resp_str}"
            );
        }
        pl_apple_app_destroy(app);
    }
}

#[test]
fn rendezvous_servers_normalize_parse_and_actions() {
    use piulink_apple_app::state::{
        build_candidate_rendezvous_servers, default_rendezvous_servers,
        normalize_rendezvous_server, parse_rendezvous_servers,
    };

    assert_eq!(
        normalize_rendezvous_server("https://47.93.41.226:8443"),
        Some("https://47.93.41.226:8443/piulink/".into())
    );
    assert_eq!(
        normalize_rendezvous_server("HTTPS://ATIPIU.ORG:8443/piulink"),
        Some("https://atipiu.org:8443/piulink/".into())
    );
    assert_eq!(
        normalize_rendezvous_server("https://relay.example.com/piulink/"),
        Some("https://relay.example.com/piulink/".into())
    );
    assert_eq!(normalize_rendezvous_server("http://insecure.example.com"), None);
    assert_eq!(normalize_rendezvous_server(""), None);

    let parsed = parse_rendezvous_servers(
        "https://a.example.com:8443\nhttps://b.example.com/piulink, https://A.EXAMPLE.COM:8443/piulink/; invalid",
    );
    assert_eq!(
        parsed,
        vec![
            "https://a.example.com:8443/piulink/".to_owned(),
            "https://b.example.com/piulink/".to_owned(),
        ]
    );
    assert_eq!(parse_rendezvous_servers("   \n , ; "), default_rendezvous_servers());

    let candidates = build_candidate_rendezvous_servers(
        "https://invite.example.com:8443/piulink/join#room.host.fp.sec.192.168.1.2",
        &[
            "https://47.93.41.226:8443/piulink/".into(),
            "https://invite.example.com:8443/piulink/".into(),
            "https://atipiu.org:8443/piulink/".into(),
        ],
    );
    assert_eq!(
        candidates,
        vec![
            "https://invite.example.com:8443/piulink/".to_owned(),
            "https://47.93.41.226:8443/piulink/".to_owned(),
            "https://atipiu.org:8443/piulink/".to_owned(),
        ]
    );

    // macOS controller: save & reset rendezvous servers and refresh invite link prefix
    let mut mac = AppleAppController::new(false);
    assert_eq!(mac.state.rendezvous_servers, default_rendezvous_servers());
    let save_res = mac.dispatch_mac_action(
        "saveRendezvousServers",
        &json!({ "servers": "https://custom1.example.com:8443\nhttps://atipiu.org:8443/piulink/" }),
    );
    assert!(save_res.ok, "saveRendezvousServers failed: {save_res:?}");
    assert_eq!(
        mac.state.rendezvous_servers,
        vec![
            "https://custom1.example.com:8443/piulink/".to_owned(),
            "https://atipiu.org:8443/piulink/".to_owned(),
        ]
    );
    assert!(
        mac.state
            .host_settings
            .invite_link
            .as_deref()
            .unwrap_or("")
            .starts_with("https://custom1.example.com:8443/piulink/join#"),
        "expected invite link to use new primary server, got {:?}",
        mac.state.host_settings.invite_link
    );

    // Invalid non-empty input must return an error and keep existing servers unchanged
    let invalid_res = mac.dispatch_mac_action(
        "saveRendezvousServers",
        &json!({ "servers": "http://insecure.example.com\nnot-a-url" }),
    );
    assert!(!invalid_res.ok, "invalid rendezvous input should fail");
    assert!(mac.state.form_error.is_some());
    assert_eq!(
        mac.state.rendezvous_servers,
        vec![
            "https://custom1.example.com:8443/piulink/".to_owned(),
            "https://atipiu.org:8443/piulink/".to_owned(),
        ]
    );
    // Explicit "official" / "default" resets to defaults
    let official_res = mac.dispatch_mac_action(
        "saveRendezvousServers",
        &json!({ "servers": "official" }),
    );
    assert!(official_res.ok);
    assert_eq!(mac.state.rendezvous_servers, default_rendezvous_servers());

    let reset_res = mac.dispatch_mac_action("resetRendezvousServers", &json!({}));
    assert!(reset_res.ok);
    assert_eq!(mac.state.rendezvous_servers, default_rendezvous_servers());
    assert!(
        mac.state
            .host_settings
            .invite_link
            .as_deref()
            .unwrap_or("")
            .starts_with("https://47.93.41.226:8443/piulink/join#")
    );

    // iOS controller: save & reset rendezvous servers
    let mut ios = AppleAppController::new(true);
    let ios_save = ios.dispatch_ios_command(
        "saveRendezvousServers",
        &json!({ "servers": ["https://ios-relay.example.com:8443"] }),
    );
    assert!(ios_save.ok);
    assert_eq!(
        ios.state.rendezvous_servers,
        vec!["https://ios-relay.example.com:8443/piulink/".to_owned()]
    );
    let ios_reset = ios.dispatch_ios_command("resetRendezvousServers", &json!({}));
    assert!(ios_reset.ok);
    assert_eq!(ios.state.rendezvous_servers, default_rendezvous_servers());

    // Markup injection check
    let html = piulink_apple_app::markup::build_macos_matte_html()
        .expect("build_macos_matte_html should succeed");
    assert!(html.contains("自定义打洞服务器列表"));
    assert!(html.contains("p-rendezvous-input"));
    assert!(html.contains("saveRendezvousServers"));
    assert!(html.contains("resetRendezvousServers"));
}

#[test]
fn macos_permission_guide_supports_both_classic_and_modern_protection_override() {
    let mut ctrl = AppleAppController::new(false);
    ctrl.state.host_settings.screen_access_allowed = false;
    ctrl.state.host_settings.input_access_allowed = false;

    // Classic macOS (13-26): Accessibility pane
    ctrl.state.host_settings.macos_major_version = 15;
    ctrl.state.host_settings.macos_protection_override_ui = false;

    let screen_res = ctrl.dispatch_live_or_host_cmd("open-screen-access", &json!({}));
    assert!(screen_res.ok);
    assert_eq!(screen_res.permission_guide.as_deref(), Some("screen"));
    assert_eq!(
        screen_res.external_url.as_deref(),
        Some("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")
    );
    assert!(screen_res.message.contains("录屏与系统录音"));

    let classic_input_res = ctrl.dispatch_live_or_host_cmd("request-input-access", &json!({}));
    assert!(classic_input_res.ok);
    assert_eq!(
        classic_input_res.permission_guide.as_deref(),
        Some("accessibility")
    );
    assert_eq!(
        classic_input_res.external_url.as_deref(),
        Some("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
    );
    assert!(classic_input_res.message.contains("辅助功能"));
    assert!(!classic_input_res.message.contains("覆盖系统保护"));

    // Modern macOS (27+): System & App Protection Override pane
    ctrl.state.host_settings.macos_major_version = 27;
    ctrl.state.host_settings.macos_protection_override_ui = true;
    let modern_input_res = ctrl.dispatch_live_or_host_cmd("request-input-access", &json!({}));
    assert!(modern_input_res.ok);
    assert_eq!(
        modern_input_res.permission_guide.as_deref(),
        Some("accessibility")
    );
    assert!(modern_input_res.message.contains("系统与 App 保护覆盖"));
    assert!(modern_input_res.message.contains("最近请求"));
    assert!(modern_input_res.message.contains("覆盖系统保护"));

    let poll_res = ctrl.dispatch_live_or_host_cmd("poll-missing-permissions", &json!({}));
    assert!(poll_res.ok);
}
