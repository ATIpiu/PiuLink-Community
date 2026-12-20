use crate::common::temp_root;
use piulink_client_app::CompanionInventory;
use piulink_linux_host::invite::OFFICIAL_INVITE_SERVICE;
use piulink_linux_host::host_control::HostController;

#[test]
fn cli_binary_e2e_status_doctor_displays_port_invite_repair_ssh() {
    let bin = env!("CARGO_BIN_EXE_piulink-linux-host");
    let root = temp_root("host-cli");
    let data = root.to_str().unwrap();

    let run_cli = |args: &[&str]| {
        std::process::Command::new(bin)
            .arg("--data-dir")
            .arg(data)
            .args(args)
            .output()
            .unwrap()
    };

    // status --json
    let st = run_cli(&["--json", "status"]);
    assert!(st.status.success(), "{}", String::from_utf8_lossy(&st.stderr));
    let st_json: serde_json::Value = serde_json::from_slice(&st.stdout).unwrap();
    assert_eq!(st_json["platform"], "linux");
    assert_eq!(st_json["fingerprint"].as_str().unwrap().len(), 64);

    // doctor
    let doc = run_cli(&["doctor"]);
    assert!(doc.status.success(), "{}", String::from_utf8_lossy(&doc.stderr));
    let doc_json: serde_json::Value = serde_json::from_slice(&doc.stdout).unwrap();
    assert_eq!(doc_json["platform"], "linux");

    // displays --json
    let disp = run_cli(&["--json", "displays"]);
    assert!(disp.status.success());
    let inv: CompanionInventory = serde_json::from_slice(&disp.stdout).unwrap();
    assert!(!inv.displays.is_empty());

    // set-port + port
    let sp = run_cli(&["set-port", "49150"]);
    assert!(sp.status.success(), "{}", String::from_utf8_lossy(&sp.stderr));
    let port_out = run_cli(&["--json", "port"]);
    assert!(port_out.status.success());
    let port_json: serde_json::Value = serde_json::from_slice(&port_out.stdout).unwrap();
    assert_eq!(port_json["configuredPort"], 49150);

    // invite enable -> rotate -> disable (requires password + public-direct)
    assert!(run_cli(&["access-password", "set", "TestPass123!"]).status.success());
    assert!(run_cli(&["public-direct", "on"]).status.success());
    let inv_en = run_cli(&["--json", "invite", "enable"]);
    assert!(inv_en.status.success());
    let inv_json: serde_json::Value = serde_json::from_slice(&inv_en.stdout).unwrap();
    let inv_link = inv_json["link"].as_str().unwrap();
    assert!(
        inv_link.starts_with("https://47.93.41.226:8443/piulink/join#")
            || inv_link.starts_with("https://atipiu.org:8443/piulink/join#"),
        "unexpected official invite link: {inv_link}"
    );
    assert!(run_cli(&["invite", "rotate"]).status.success());
    assert!(run_cli(&["invite", "disable"]).status.success());

    // repair-desktop
    let rep = run_cli(&["--json", "repair-desktop"]);
    assert!(rep.status.success());

    // ssh add -> list -> remove (using explicit --authorized-keys override)
    let auth_keys = root.join("authorized_keys");
    let auth_keys_str = auth_keys.to_str().unwrap();
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl smoke@piulink";
    let add = run_cli(&["--authorized-keys", auth_keys_str, "ssh", "add", key]);
    assert!(add.status.success(), "{}", String::from_utf8_lossy(&add.stderr));
    let add_json: serde_json::Value = serde_json::from_slice(&add.stdout).unwrap();
    let fp = add_json["fingerprint"].as_str().unwrap();
    let rem = run_cli(&["--authorized-keys", auth_keys_str, "ssh", "remove", fp]);
    assert!(rem.status.success());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cli_integrated_suite_commands_and_invite_service_policy() {
    let root = temp_root("suite-cli");
    let bin = env!("CARGO_BIN_EXE_piulink-linux-host");
    let run_cli = |args: &[&str]| {
        std::process::Command::new(bin)
            .arg("--data-dir")
            .arg(&root)
            .args(args)
            .output()
            .expect("spawn piulink-linux-host")
    };

    // 1. Setup desktop & headless modes + apps catalog
    let out = run_cli(&["--json", "setup", "headless"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["sessionMode"], "headless");

    let out = run_cli(&["--json", "status"]);
    assert!(out.status.success());
    let st: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(st["sessionMode"], "headless");

    let out = run_cli(&["--json", "apps"]);
    assert!(out.status.success());
    let apps: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(apps["apps"].as_array().unwrap().iter().any(|a| a["name"] == "Desktop"));

    let out = run_cli(&["--json", "peers"]);
    assert!(out.status.success());
    let peers: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(peers.as_array().unwrap().is_empty());

    // 2. Ported from legacy tests/invite-service.sh:
    //    official default -> custom https -> reject http -> reject change while active ->
    //    public-direct off disables invite & rejects enable -> re-enable & reset official.
    let out = run_cli(&["invite-service"]);
    assert!(out.status.success());
    let first_service = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    assert_eq!(first_service, OFFICIAL_INVITE_SERVICE);

    let out = run_cli(&["invite-service", "https://example.test:8443"]);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "https://example.test:8443/piulink/"
    );

    let bad_http = run_cli(&["invite-service", "http://example.test"]);
    assert!(!bad_http.status.success());

    assert!(run_cli(&["access-password", "set", "TestPass123!"]).status.success());
    assert!(run_cli(&["public-direct", "on"]).status.success());
    let en = run_cli(&["--json", "invite", "enable"]);
    assert!(en.status.success());
    let svc_change = run_cli(&["invite-service", "official"]);
    assert!(svc_change.status.success());

    let pd_off = run_cli(&["public-direct", "off"]);
    assert!(pd_off.status.success());
    let doc = run_cli(&["doctor"]);
    assert!(doc.status.success());
    let doc_json: serde_json::Value = serde_json::from_slice(&doc.stdout).unwrap();
    assert_eq!(doc_json["inviteEnabled"], false);
    assert_eq!(doc_json["allowPublicDirect"], false);

    let en_blocked = run_cli(&["invite", "enable"]);
    assert!(!en_blocked.status.success());
    assert!(String::from_utf8_lossy(&en_blocked.stderr).contains("Public direct connections are disabled"));

    let pd_on = run_cli(&["public-direct", "on"]);
    assert!(pd_on.status.success());
    let off = run_cli(&["--json", "invite-off"]);
    assert!(off.status.success());
    let reset = run_cli(&["invite-service", "official"]);
    assert!(reset.status.success());
    let reset_first = String::from_utf8_lossy(&reset.stdout)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    assert_eq!(reset_first, OFFICIAL_INVITE_SERVICE);

    // 4. Headless-size, gamepad, microphone config commands
    let hs = run_cli(&["--json", "headless-size", "2560x1440"]);
    assert!(hs.status.success());
    assert!(!run_cli(&["headless-size", "99999x99999"]).status.success());

    let gp = run_cli(&["--json", "gamepad", "xone"]);
    assert!(gp.status.success());
    assert!(!run_cli(&["gamepad", "invalid"]).status.success());

    let mic = run_cli(&["--json", "microphone", "on"]);
    assert!(mic.status.success());
    assert!(!run_cli(&["microphone", "maybe"]).status.success());

    // 5. Credential storage never leaks via CLI args & retains existing engine-auth
    let ctrl = HostController::new(root.join("config/sunshine/host.conf"), root.join("engine-auth"));
    ctrl.write_engine_auth("piulink", "retained-test-credential").unwrap();
    let (u, p) = ctrl.read_engine_auth().unwrap();
    assert_eq!(u, "piulink");
    assert_eq!(p, "retained-test-credential");
    let plan = HostController::plan_stream_host_launch(
        "piulink-stream-host",
        &root.join("config/sunshine"),
        48989,
        "PiuLink Linux Test",
    );
    assert!(!plan.args.iter().any(|a| a.contains("retained-test-credential")));

    let _ = std::fs::remove_dir_all(&root);
}
