use piulink_client_app::{CompanionInventory, DisplaySelectionRequest};
use piulink_linux_host::auto_unlock::{
    is_valid_credential, parse_gdbus_screensaver_active, parse_locked_hint, plan_idle_inhibitor,
    plan_loginctl_lock_query, plan_loginctl_unlock, AutoUnlockController, UnlockTriggerStatus,
};
use piulink_linux_host::companion::{
    authorize_http_route, is_local, CompanionServer, CompanionServerConfig,
    MARKER_DISPLAY_INVENTORY, MARKER_FINGERPRINT,
};
use piulink_linux_host::display::{
    build_companion_inventory, parse_niri_outputs_json, parse_xrandr_query,
    plan_display_selection, select_xrandr_display, DisplayBackend, DisplayRestoreJournal,
};
use piulink_linux_host::host_state::{
    is_valid_custom_port, HostStateStore, PairedDevice, XdgPaths, DEFAULT_HTTP_PORT,
};
use piulink_linux_host::invite::{normalize_service_url, InviteManager, OFFICIAL_INVITE_SERVICE};
use piulink_linux_host::microphone::{parse_pactl_short_sources, MicrophoneManager};
use piulink_linux_host::ssh_approval::{compute_openssh_fingerprint, SshApprovalManager};
use piulink_linux_host::sunshine_control::{LifecycleAction, SunshineConfig, SunshineController};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use uuid::Uuid;

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "piulink-linux-host-test-{tag}-{}",
        Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const SAMPLE_XRANDR: &str = "\
Screen 0: minimum 320 x 200, current 4480 x 1440, maximum 16384 x 16384
HDMI-0 disconnected (normal left inverted right x axis y axis)
DP-0 connected primary 2560x1440+0+0 (normal left inverted right x axis y axis) 597mm x 336mm
   2560x1440    143.91*+ 120.00    59.95
   1920x1080    120.00    60.00
DP-2 connected 1920x1080+2560+180 (normal left inverted right x axis y axis) 527mm x 296mm
   1920x1080     60.00*+
DP-3 disconnected (normal left inverted right x axis y axis)
";

const SAMPLE_NIRI_OUTPUTS: &str = r#"{
  "DP-1": {
    "name": "DP-1",
    "modes": [
      { "width": 2560, "height": 1440, "refresh_rate": 144000 },
      { "width": 1920, "height": 1080, "refresh_rate": 60000 }
    ],
    "current_mode": 0,
    "logical": { "x": 0, "y": 0, "width": 2560, "height": 1440, "transform": "Normal" }
  },
  "HDMI-A-1": {
    "name": "HDMI-A-1",
    "modes": [
      { "width": 1920, "height": 1080, "refresh_rate": 60000 }
    ],
    "current_mode": 0,
    "logical": { "x": 2560, "y": 0, "width": 1080, "height": 1920, "transform": "90" }
  }
}"#;

#[test]
fn host_state_xdg_persistence_ports_and_devices() {
    let root = temp_root("state");
    let paths = XdgPaths::from_root(root.clone());
    let mut store = HostStateStore::open(paths.clone()).unwrap();
    let fp = store.host_fingerprint().to_string();
    assert_eq!(fp.len(), 64);
    assert_eq!(store.data().configured_http_port(), DEFAULT_HTTP_PORT);

    // Port validation rejects Companion (48011) and File Transfer (48012) collisions
    assert!(!is_valid_custom_port(80));
    assert!(!is_valid_custom_port(48011));
    assert!(!is_valid_custom_port(48010)); // +1 == 48011
    assert!(!is_valid_custom_port(48002)); // +9 == 48011
    assert!(!is_valid_custom_port(47990)); // +21 == 48011
    assert!(is_valid_custom_port(49100));

    store.set_custom_port(Some(49100)).unwrap();
    assert_eq!(store.data().derived_ports().https, 49095);
    assert_eq!(store.data().derived_ports().admin, 49101);
    assert_eq!(store.data().derived_ports().rtsp, 49121);
    assert!(store.set_custom_port(Some(48011)).is_err());

    let dev_fp = "AB".repeat(32);
    store
        .upsert_device(PairedDevice {
            uuid: "dev-1".to_string(),
            name: "SteamDeck".to_string(),
            fingerprint: dev_fp.clone(),
            access_key_fingerprint: None,
            trusted: true,
            addresses: vec!["192.168.1.99".to_string()],
            transfer_token: Some("tok".to_string()),
        })
        .unwrap();

    // Reload from disk and verify persistence
    let reloaded = HostStateStore::open(paths).unwrap();
    assert_eq!(reloaded.host_fingerprint(), fp);
    assert_eq!(reloaded.data().configured_http_port(), 49100);
    assert_eq!(reloaded.data().devices.len(), 1);
    assert_eq!(reloaded.data().devices[0].name, "SteamDeck");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn xrandr_parser_preserves_capture_indices_and_modes() {
    let displays = parse_xrandr_query(SAMPLE_XRANDR, false);
    assert_eq!(displays.len(), 2);

    // HDMI-0 was disconnected at index 0, so DP-0 MUST be index 1!
    assert_eq!(displays[0].capture_index, 1);
    assert_eq!(displays[0].device_id, "linux-x11-DP-0");
    assert!(displays[0].is_primary);
    assert_eq!(displays[0].width, 2560);
    assert_eq!(displays[0].height, 1440);
    assert_eq!(displays[0].refresh_rate, 144);
    assert_eq!(displays[0].bounds.x, 0);
    assert_eq!(displays[0].bounds.y, 0);
    assert!(displays[0].modes.len() >= 4);

    assert_eq!(displays[1].capture_index, 2);
    assert_eq!(displays[1].device_id, "linux-x11-DP-2");
    assert!(!displays[1].is_primary);
    assert_eq!(displays[1].bounds.x, 2560);
    assert_eq!(displays[1].bounds.y, 180);
    assert_eq!(displays[1].refresh_rate, 60);

    let selected = select_xrandr_display(SAMPLE_XRANDR, Some(2), false).unwrap();
    assert_eq!(selected.connector, "DP-2");

    // Selection planner for exclusive X11 mode turns off other connector
    let plan = plan_display_selection(
        &displays,
        &DisplaySelectionRequest {
            device_id: Some("linux-x11-DP-0".to_string()),
            exclusive: true,
            width: Some(2560),
            height: Some(1440),
            fps: Some(144),
        },
    )
    .unwrap();
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].program, "xrandr");
    assert!(plan[0].args.contains(&"DP-2".to_string()));
    assert!(plan[0].args.contains(&"--off".to_string()));
}

#[test]
fn niri_outputs_json_parser_handles_rotation_and_inventory() {
    let displays = parse_niri_outputs_json(SAMPLE_NIRI_OUTPUTS, Some("DP-1")).unwrap();
    assert_eq!(displays.len(), 2);

    let dp1 = displays.iter().find(|d| d.connector == "DP-1").unwrap();
    assert!(dp1.is_primary);
    assert_eq!(dp1.backend, DisplayBackend::Niri);
    assert_eq!(dp1.width, 2560);
    assert_eq!(dp1.height, 1440);
    assert_eq!(dp1.refresh_rate, 144);

    // HDMI-A-1 has transform "90", so width & height are swapped (1080x1920)
    let hdmi = displays.iter().find(|d| d.connector == "HDMI-A-1").unwrap();
    assert!(!hdmi.is_primary);
    assert_eq!(hdmi.width, 1080);
    assert_eq!(hdmi.height, 1920);
    assert_eq!(hdmi.refresh_rate, 60);

    let inv = build_companion_inventory(&displays, Some("linux-niri-DP-1"));
    assert_eq!(inv.displays.len(), 2);
    assert_eq!(inv.selected_display().unwrap().device_id, "linux-niri-DP-1");
}

#[test]
fn display_restore_journal_roundtrip_and_repair() {
    let root = temp_root("journal");
    let journal = DisplayRestoreJournal::new(root.join("display-recovery.json"));
    assert!(journal.load_pending().is_none());

    let displays = parse_xrandr_query(SAMPLE_XRANDR, false);
    let entry = journal
        .begin_session(DisplayBackend::X11, displays)
        .unwrap();
    assert_eq!(journal.load_pending().unwrap().session_id, entry.session_id);
    assert_eq!(entry.restore_commands[0].program, "xrandr");

    // Dry-run reports planned commands without clearing the journal.
    let dry = journal.repair_desktop_dry_run().unwrap();
    assert!(dry.had_pending_journal);
    assert!(!dry.planned_commands.is_empty());
    assert!(journal.load_pending().is_some());

    // Failed restore command MUST retain the journal on disk.
    let err = journal
        .repair_desktop_with(|_| anyhow::bail!("simulated xrandr failure"))
        .unwrap_err();
    assert!(err.to_string().contains("display restore command failed"));
    assert!(journal.load_pending().is_some());

    // Successful execution runs all commands and clears the journal.
    let mut executed = Vec::new();
    let report = journal
        .repair_desktop_with(|plan| {
            executed.push(plan.program.clone());
            Ok(())
        })
        .unwrap();
    assert!(report.had_pending_journal);
    assert_eq!(
        report.restored_session_id.as_deref(),
        Some(entry.session_id.as_str())
    );
    assert_eq!(executed, vec!["xrandr".to_string()]);
    assert!(!report.planned_commands.is_empty());
    assert!(journal.load_pending().is_none());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn companion_tcp_server_serves_marker_02_03_and_http() {
    let fp = "DE".repeat(32);
    let displays = parse_xrandr_query(SAMPLE_XRANDR, false);
    let mut server = CompanionServer::start(
        "127.0.0.1:0".parse().unwrap(),
        CompanionServerConfig {
            host_fingerprint: fp.clone(),
            ssh_port: 2222,
            username: "linuxuser".to_string(),
            displays,
            allow_insecure_loopback: true,
            ..Default::default()
        },
    )
    .unwrap();
    let addr = server.local_addr();

    // 1. Marker 0x02: exact 64-byte ASCII fingerprint
    let mut s1 = TcpStream::connect(addr).unwrap();
    s1.write_all(&[MARKER_FINGERPRINT]).unwrap();
    let mut got_fp = [0u8; 64];
    s1.read_exact(&mut got_fp).unwrap();
    assert_eq!(std::str::from_utf8(&got_fp).unwrap(), fp);

    // 2. Marker 0x03: 4-byte BE length-prefixed CompanionInventory JSON
    let mut s2 = TcpStream::connect(addr).unwrap();
    s2.write_all(&[MARKER_DISPLAY_INVENTORY]).unwrap();
    let mut len_buf = [0u8; 4];
    s2.read_exact(&mut len_buf).unwrap();
    let len = u32::from_be_bytes(len_buf) as usize;
    let mut body = vec![0u8; len];
    s2.read_exact(&mut body).unwrap();
    let inv: CompanionInventory = serde_json::from_slice(&body).unwrap();
    assert_eq!(inv.displays.len(), 2);
    assert_eq!(inv.displays[0].device_id, "linux-x11-DP-0");
    assert!(inv.displays[0].is_selected);

    // 3. HTTP GET /v1/ssh
    let mut s3 = TcpStream::connect(addr).unwrap();
    s3.write_all(b"GET /v1/ssh HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut http_resp = String::new();
    s3.read_to_string(&mut http_resp).unwrap();
    assert!(http_resp.starts_with("HTTP/1.1 200 OK"));
    assert!(http_resp.contains("\"username\":\"linuxuser\""));
    assert!(http_resp.contains("\"port\":2222"));

    // 4. HTTP POST /v1/displays/select
    let sel_body = r#"{"deviceId":"linux-x11-DP-0","exclusive":false,"width":2560,"height":1440}"#;
    let req = format!(
        "POST /v1/displays/select HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        sel_body.len(),
        sel_body
    );
    let mut s4 = TcpStream::connect(addr).unwrap();
    s4.write_all(req.as_bytes()).unwrap();
    let mut sel_resp = String::new();
    s4.read_to_string(&mut sel_resp).unwrap();
    assert!(sel_resp.starts_with("HTTP/1.1 200 OK"));
    assert!(sel_resp.contains("\"status\":\"ready\""));

    server.stop();
}

#[test]
fn microphone_pactl_parser_planner_and_lease_persistence() {
    let root = temp_root("mic");
    let path = root.join("mic.json");
    let mut mgr = MicrophoneManager::open(path.clone()).unwrap();
    mgr.set_devices("piulink_mic_sink", "piulink_mic_src").unwrap();
    mgr.select_lease("OWNERFP", "lease-1").unwrap();
    assert!(mgr.owns_lease("OWNERFP", "lease-1"));

    let pactl_out = "42\talsa_input.pci-0000\tPipeWire\ts32le 2ch 48000Hz\tSUSPENDED\n\
                     43\tpiulink_mic_src\tPipeWire\ts16le 1ch 16000Hz\tRUNNING\n";
    let status = mgr.status_from_pactl(pactl_out);
    assert!(status.supported);
    assert!(status.in_use);

    let (sup, active) = parse_pactl_short_sources(pactl_out, "missing_source");
    assert!(!sup && !active);

    let setup = mgr.plan_setup_commands();
    assert!(setup.iter().any(|c| c.program == "pactl"));
    let pacat = mgr.plan_pacat_command();
    assert_eq!(pacat.program, "pacat");
    assert!(pacat.args.contains(&"--device=piulink_mic_sink".to_string()));

    let reloaded = MicrophoneManager::open(path).unwrap();
    assert!(reloaded.owns_lease("OWNERFP", "lease-1"));

    assert!(mgr.release_lease("OWNERFP", "lease-1").unwrap());
    assert!(!mgr.owns_lease("OWNERFP", "lease-1"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn auto_unlock_controller_and_loginctl_planner() {
    assert!(is_valid_credential("secret-pass"));
    assert!(!is_valid_credential(""));
    assert!(!is_valid_credential("bad\0pass"));

    assert_eq!(parse_locked_hint("LockedHint=yes\n"), Some(true));
    assert_eq!(parse_locked_hint("no"), Some(false));
    assert!(parse_gdbus_screensaver_active("(true,)"));
    assert!(!parse_gdbus_screensaver_active("(false,)"));

    let unlock_cmd = plan_loginctl_unlock("c2").unwrap();
    assert_eq!(unlock_cmd.program, "loginctl");
    assert_eq!(unlock_cmd.args, vec!["unlock-session", "--", "c2"]);
    assert!(plan_loginctl_unlock("--bad-flag").is_err());

    let query_cmd = plan_loginctl_lock_query("c2").unwrap();
    assert_eq!(query_cmd.program, "loginctl");
    assert!(query_cmd.args.contains(&"--".to_string()));
    assert!(plan_loginctl_lock_query("-x").is_err());

    let inhibit = plan_idle_inhibitor("Streaming", &["piulink-linux-host", "serve"]);
    assert_eq!(inhibit.program, "systemd-inhibit");
    assert!(inhibit.args.contains(&"--".to_string()));

    let mut ctrl = AutoUnlockController::new(Duration::from_secs(10));
    let t0 = Instant::now();
    assert_eq!(
        ctrl.evaluate_trigger("pass", false, true, t0),
        UnlockTriggerStatus::AlreadyUnlocked
    );
    assert_eq!(
        ctrl.evaluate_trigger("pass", true, true, t0),
        UnlockTriggerStatus::Started
    );
    // In progress -> cooldown
    assert_eq!(
        ctrl.evaluate_trigger("pass", true, true, t0 + Duration::from_secs(1)),
        UnlockTriggerStatus::Cooldown
    );
    ctrl.finish_attempt();
    // Still inside 10s cooldown
    assert_eq!(
        ctrl.evaluate_trigger("pass", true, true, t0 + Duration::from_secs(5)),
        UnlockTriggerStatus::Cooldown
    );
    // After 10s cooldown -> allowed again
    assert_eq!(
        ctrl.evaluate_trigger("pass", true, true, t0 + Duration::from_secs(11)),
        UnlockTriggerStatus::Started
    );
}

#[test]
fn invite_lifecycle_enable_rotate_disable_and_service_validation() {
    let root = temp_root("invite");
    let mut store = HostStateStore::open(XdgPaths::from_root(root.clone())).unwrap();

    assert_eq!(OFFICIAL_INVITE_SERVICE, "https://47.93.41.226:8443/piulink/");
    assert_eq!(
        normalize_service_url("official").unwrap(),
        OFFICIAL_INVITE_SERVICE
    );
    assert_eq!(
        normalize_service_url("https://relay.example.com").unwrap(),
        "https://relay.example.com/piulink/"
    );
    assert_eq!(
        normalize_service_url("https://relay.example.com/piulink").unwrap(),
        "https://relay.example.com/piulink/"
    );
    assert!(normalize_service_url("https://relay.example.com/other").is_err());
    assert!(normalize_service_url("http://insecure.example.com").is_err());

    // Configure host password and enable public-direct before creating an invitation.
    store.set_access_password_hash(Some("test-hash".to_string())).unwrap();
    store.set_allow_public_direct(true).unwrap();

    // Official service invite link matches HostInvite.Parse format:
    // https://atipiu.org:8443/piulink/join#<64-lower-hex>.<uuid-D>
    let (official_link, _) = InviteManager::enable(&mut store).unwrap();
    let official_frag = official_link
        .strip_prefix("https://47.93.41.226:8443/piulink/join#")
        .expect("official invite link must start with official /piulink/join#");
    let (room_hex, id_str) = official_frag
        .split_once('.')
        .expect("invite fragment must be <room>.<hostId>");
    assert_eq!(room_hex.len(), 64);
    assert!(room_hex
        .chars()
        .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
    assert_eq!(id_str, store.host_id());
    assert!(Uuid::parse_str(id_str).is_ok());
    InviteManager::disable(&mut store).unwrap();

    InviteManager::set_service(&mut store, "https://relay.example.com").unwrap();
    let (link1, reg1) = InviteManager::enable(&mut store).unwrap();
    assert!(link1.starts_with("https://relay.example.com/piulink/join#"));
    assert_eq!(reg1.service_url, "https://relay.example.com/piulink/");
    assert_eq!(reg1.ttl_secs, 90);

    // Cannot change service while invite is active
    assert!(InviteManager::set_service(&mut store, "official").is_err());

    let (link2, reg2) = InviteManager::rotate(&mut store).unwrap();
    assert_ne!(link1, link2);
    assert_ne!(reg1.owner_token, reg2.owner_token);

    InviteManager::disable(&mut store).unwrap();
    assert!(!InviteManager::status(&store).enabled);
    assert!(InviteManager::build_registration_payload(&store).is_none());

    // Disabling public-direct blocks invite creation
    store.set_allow_public_direct(false).unwrap();
    assert!(InviteManager::enable(&mut store).is_err());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ssh_approval_and_authorized_keys_crud() {
    let root = temp_root("ssh");
    let mgr = SshApprovalManager::new(
        root.join("ssh-pending.json"),
        root.join("authorized_keys"),
    );

    // Valid synthetic ssh-ed25519 key (base64 of 51 bytes)
    let key1 = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl tablet@piulink";
    let key2 = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIB9J3u5l7N8m2Q1r4S6t8V0w2X4y6Z8a0B2c4D6e8F0g laptop@piulink";

    let fp1 = compute_openssh_fingerprint(key1).unwrap();
    assert!(fp1.starts_with("SHA256:"));
    assert!(compute_openssh_fingerprint("invalid-key").is_err());

    let req = mgr.create_request(key1, "My Tablet", "192.168.1.44").unwrap();
    assert_eq!(req.fingerprint, fp1);
    assert_eq!(mgr.pending().unwrap().id, req.id);

    // Wrong fingerprint fails
    assert!(mgr.approve(&req.id, "SHA256:wrong").is_err());

    // Correct approval writes to authorized_keys and clears pending
    let approved = mgr.approve(&req.id, &fp1).unwrap();
    assert_eq!(approved.fingerprint, fp1);
    assert!(mgr.pending().is_none());

    // Add second key & verify idempotent add of key1
    mgr.add_authorized_key(key1).unwrap();
    mgr.add_authorized_key(key2).unwrap();
    let list = mgr.list_authorized_keys().unwrap();
    assert_eq!(list.len(), 2);

    // Remove by fingerprint
    assert!(mgr.remove_authorized_key(&fp1).unwrap());
    let list_after = mgr.list_authorized_keys().unwrap();
    assert_eq!(list_after.len(), 1);
    assert_eq!(list_after[0].comment.as_deref(), Some("laptop@piulink"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn sunshine_conf_port_persistence_and_lifecycle_planner() {
    let root = temp_root("sunshine");
    let conf_path = root.join("sunshine.conf");
    let auth_path = root.join("engine-auth");

    std::fs::write(&conf_path, "# comment\nencoder = vaapi\nport = 48989\n").unwrap();
    let ctrl = SunshineController::new(conf_path.clone(), auth_path);
    let cfg = ctrl.read_config().unwrap();
    assert_eq!(cfg.get("encoder"), Some("vaapi"));
    assert_eq!(cfg.configured_port(), 48989);

    let updated = ctrl.persist_port(Some(49200)).unwrap();
    assert_eq!(updated, 49200);

    let reloaded = SunshineConfig::load(&conf_path).unwrap();
    assert_eq!(reloaded.configured_port(), 49200);
    assert_eq!(reloaded.get("encoder"), Some("vaapi"));

    ctrl.write_engine_auth("piulink", "secret123").unwrap();
    assert_eq!(
        ctrl.read_engine_auth().unwrap(),
        ("piulink".to_string(), "secret123".to_string())
    );

    let restart = SunshineController::plan_systemd_action(LifecycleAction::Restart);
    assert_eq!(restart.program, "systemctl");
    assert_eq!(restart.args, vec!["--user", "restart", "piulink-host.service"]);

    let _ = std::fs::remove_dir_all(&root);
}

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
    assert!(inv_json["link"]
        .as_str()
        .unwrap()
        .starts_with("https://atipiu.org:8443/piulink/join#"));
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
fn companion_rejects_unauthenticated_protected_routes_and_bad_http_framing() {
    let fp = "FE".repeat(32);
    let displays = parse_xrandr_query(SAMPLE_XRANDR, false);
    let cfg = CompanionServerConfig {
        host_fingerprint: fp.clone(),
        ssh_port: 22,
        username: "linuxuser".to_string(),
        displays,
        allow_insecure_loopback: false,
        ..Default::default()
    };

    // Remote non-local peer is denied on /v1/ssh and /v1/displays without TLS
    let remote_peer: std::net::SocketAddr = "203.0.113.10:50000".parse().unwrap();
    assert!(!is_local(remote_peer));
    assert_eq!(
        authorize_http_route(remote_peer, false, "GET", "/v1/ssh", &cfg),
        Err((403, "Forbidden", "paired_tls_required"))
    );
    assert_eq!(
        authorize_http_route(remote_peer, false, "GET", "/v1/displays", &cfg),
        Err((403, "Forbidden", "paired_tls_required"))
    );
    // Authenticated TLS peer is allowed even from remote IP
    assert!(authorize_http_route(remote_peer, true, "GET", "/v1/displays", &cfg).is_ok());
    assert!(authorize_http_route(remote_peer, true, "GET", "/v1/ssh", &cfg).is_ok());

    // Live server with allow_insecure_loopback = false
    let mut server = CompanionServer::start("127.0.0.1:0".parse().unwrap(), cfg).unwrap();
    let addr = server.local_addr();
    assert!(server.is_alive());

    // Marker 0x02 remains public
    let mut s_fp = TcpStream::connect(addr).unwrap();
    s_fp.write_all(&[MARKER_FINGERPRINT]).unwrap();
    let mut got_fp = [0u8; 64];
    s_fp.read_exact(&mut got_fp).unwrap();
    assert_eq!(std::str::from_utf8(&got_fp).unwrap(), fp);

    // Marker 0x03 returns 403 paired_tls_required without TLS or --allow-insecure-loopback
    let mut s_m3 = TcpStream::connect(addr).unwrap();
    s_m3.write_all(&[MARKER_DISPLAY_INVENTORY]).unwrap();
    let mut m3_resp = String::new();
    s_m3.read_to_string(&mut m3_resp).unwrap();
    assert!(m3_resp.starts_with("HTTP/1.1 403 Forbidden"));
    assert!(m3_resp.contains("paired_tls_required"));

    // Plaintext /v1/displays, /v1/lock-state, /v1/displays/lease -> 403 paired_tls_required
    for req in [
        "GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n",
        "GET /v1/lock-state HTTP/1.1\r\nHost: localhost\r\n\r\n",
        "POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}",
    ] {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 403 Forbidden"), "got: {resp}");
        assert!(resp.contains("paired_tls_required"), "got: {resp}");
    }

    // Plaintext /v1/ssh is allowed from loopback (local peer)
    let mut s_ssh = TcpStream::connect(addr).unwrap();
    s_ssh
        .write_all(b"GET /v1/ssh HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut ssh_resp = String::new();
    s_ssh.read_to_string(&mut ssh_resp).unwrap();
    assert!(ssh_resp.starts_with("HTTP/1.1 200 OK"), "got: {ssh_resp}");

    // Transfer-Encoding -> 400
    let mut s_te = TcpStream::connect(addr).unwrap();
    s_te.write_all(b"POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n")
        .unwrap();
    let mut te_resp = String::new();
    s_te.read_to_string(&mut te_resp).unwrap();
    assert!(te_resp.starts_with("HTTP/1.1 400 Bad Request"), "got: {te_resp}");

    // Duplicate Content-Length -> 400
    let mut s_dup = TcpStream::connect(addr).unwrap();
    s_dup.write_all(b"POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}")
        .unwrap();
    let mut dup_resp = String::new();
    s_dup.read_to_string(&mut dup_resp).unwrap();
    assert!(dup_resp.starts_with("HTTP/1.1 400 Bad Request"), "got: {dup_resp}");

    // Content-Length > 8192 -> 413
    let mut s_big = TcpStream::connect(addr).unwrap();
    s_big.write_all(b"POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: 9000\r\n\r\n")
        .unwrap();
    let mut big_resp = String::new();
    s_big.read_to_string(&mut big_resp).unwrap();
    assert!(big_resp.starts_with("HTTP/1.1 413 Payload Too Large"), "got: {big_resp}");

    // Oversized header (>8192 bytes without \r\n\r\n) -> 431
    let mut s_hdr = TcpStream::connect(addr).unwrap();
    let huge_hdr = format!("GET /v1/ssh HTTP/1.1\r\nX-Pad: {}\r\n\r\n", "A".repeat(8200));
    let _ = s_hdr.write_all(huge_hdr.as_bytes());
    let mut hdr_resp = String::new();
    let _ = s_hdr.read_to_string(&mut hdr_resp);
    assert!(
        hdr_resp.starts_with("HTTP/1.1 431 Request Header Fields Too Large"),
        "got: {hdr_resp}"
    );

    server.stop();
}

#[test]
fn niri_disabled_first_output_preserves_primary_and_contiguous_capture_index() {
    let raw = r#"{
      "DP-0": {
        "name": "DP-0",
        "modes": [{ "width": 1920, "height": 1080, "refresh_rate": 60000 }],
        "current_mode": null,
        "logical": null
      },
      "DP-1": {
        "name": "DP-1",
        "modes": [{ "width": 2560, "height": 1440, "refresh_rate": 120000 }],
        "current_mode": 0,
        "logical": { "x": 0, "y": 0, "width": 2560, "height": 1440, "transform": "Normal" }
      },
      "HDMI-A-1": {
        "name": "HDMI-A-1",
        "modes": [{ "width": 1920, "height": 1080, "refresh_rate": 60000 }],
        "current_mode": 0,
        "logical": { "x": 2560, "y": 0, "width": 1920, "height": 1080, "transform": "Normal" }
      }
    }"#;
    let displays = parse_niri_outputs_json(raw, None).unwrap();
    assert_eq!(displays.len(), 2);
    assert_eq!(displays[0].connector, "DP-1");
    assert_eq!(displays[0].capture_index, 0);
    assert!(displays[0].is_primary);
    assert_eq!(displays[1].connector, "HDMI-A-1");
    assert_eq!(displays[1].capture_index, 1);
    assert!(!displays[1].is_primary);
}

#[test]
fn sanitization_and_ssh_dedup_and_comment_preservation() {
    // Invite URL sanitization & percent encoding
    assert!(normalize_service_url("https://relay.example.com/?foo=bar").is_err());
    assert!(normalize_service_url("https://relay.example.com/#frag").is_err());
    assert!(normalize_service_url("https://user@relay.example.com/").is_err());
    assert!(normalize_service_url("https://relay.example.com/a&b").is_err());
    assert!(piulink_linux_host::invite::format_invite_link(
        "AABB",
        "TOK",
        "https://relay.example.com/",
    )
    .is_err());
    let host_uuid = "12345678-1234-4234-8234-123456789abc";
    let link = piulink_linux_host::invite::format_invite_link(
        host_uuid,
        "TOK",
        "https://relay.example.com/",
    )
    .unwrap();
    assert!(link.starts_with("https://relay.example.com/piulink/join#"));
    assert!(link.ends_with(&format!(".{host_uuid}")));

    // SSH key RFC 4253 inner type validation & fingerprint deduplication across comments
    // Key blob has inner type "ssh-ed25519" but outer claims "ssh-rsa"
    let mismatched = "ssh-rsa AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl bad@host";
    assert!(compute_openssh_fingerprint(mismatched).is_err());

    let root = temp_root("ssh-dedup");
    let mgr = SshApprovalManager::new(root.join("pending.json"), root.join("authorized_keys"));
    let k_a = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl commentA";
    let k_b = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl commentB";
    mgr.add_authorized_key(k_a).unwrap();
    mgr.add_authorized_key(k_b).unwrap();
    assert_eq!(mgr.list_authorized_keys().unwrap().len(), 1);

    // Microphone device name validation
    let mut mic = MicrophoneManager::open(root.join("mic.json")).unwrap();
    assert!(mic.set_devices("bad sink=name", "good_src").is_err());
    assert!(mic.set_devices("-leading-dash", "good_src").is_err());

    // SunshineConfig preserves comments & rejects newline injection
    let conf_path = root.join("sunshine.conf");
    std::fs::write(&conf_path, "# keep this comment\nencoder = vaapi\nport = 48989\n").unwrap();
    let ctrl = SunshineController::new(conf_path.clone(), root.join("engine-auth"));
    ctrl.persist_port(Some(49300)).unwrap();
    let rendered = std::fs::read_to_string(&conf_path).unwrap();
    assert!(rendered.contains("# keep this comment"));
    assert!(rendered.contains("port = 49300"));
    assert!(ctrl.write_engine_auth("user\ninjected", "pass").is_err());

    let mut cfg = SunshineConfig::default();
    assert!(cfg.set("key", "val\ninjected").is_err());

    // gdbus parser rejects false positives
    assert!(!parse_gdbus_screensaver_active("Error: not true"));
    assert!(parse_gdbus_screensaver_active(" (true,) \n"));

    let _ = std::fs::remove_dir_all(&root);
}

#[derive(Debug)]
struct PinnedHostSpkiVerifier {
    expected_spki_fp: String,
    provider: std::sync::Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for PinnedHostSpkiVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls_pki_types::CertificateDer<'_>,
        _intermediates: &[rustls_pki_types::CertificateDer<'_>],
        _server_name: &rustls_pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls_pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let got_fp = piulink_linux_host::host_state::compute_spki_sha256_fingerprint(
            end_entity.as_ref(),
        )
        .map_err(|_| rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
        if got_fp.eq_ignore_ascii_case(&self.expected_spki_fp) {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::NotValidForName,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn mtls_http_request(
    addr: std::net::SocketAddr,
    expected_host_fp: &str,
    client_cert_der: Vec<u8>,
    client_key_der: Vec<u8>,
    raw_http_request: &str,
) -> String {
    #[allow(deprecated)]
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let verifier = std::sync::Arc::new(PinnedHostSpkiVerifier {
        expected_spki_fp: expected_host_fp.to_string(),
        provider: provider.clone(),
    });
    let client_cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(
            vec![rustls_pki_types::CertificateDer::from(client_cert_der)],
            rustls_pki_types::PrivateKeyDer::Pkcs8(rustls_pki_types::PrivatePkcs8KeyDer::from(
                client_key_der,
            )),
        )
        .unwrap();

    let server_name = rustls_pki_types::ServerName::try_from("localhost").unwrap();
    let mut conn =
        rustls::ClientConnection::new(std::sync::Arc::new(client_cfg), server_name).unwrap();
    let mut tcp = TcpStream::connect(addr).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();

    let mut tls = rustls::Stream::new(&mut conn, &mut tcp);
    tls.write_all(raw_http_request.as_bytes()).unwrap();
    tls.flush().unwrap();

    let mut resp = String::new();
    match tls.read_to_string(&mut resp) {
        Ok(_) => resp,
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
            ) && !resp.is_empty() =>
        {
            resp
        }
        Err(err) => panic!("mTLS read failed: {err} (partial: {resp})"),
    }
}

#[test]
fn companion_mtls_enforces_paired_client_certs_and_updates_display_state() {
    let root = temp_root("mtls");
    let paths = XdgPaths::from_root(root.clone());
    let mut store = HostStateStore::open(paths.clone()).unwrap();

    // Verify Host X.509 cert + key PEM persisted & fingerprint equals DER SPKI SHA-256
    assert!(paths.host_cert_file().exists());
    assert!(paths.host_key_file().exists());
    let expected_spki_fp = piulink_linux_host::host_state::compute_spki_sha256_fingerprint(
        &store.tls_identity().cert_der,
    )
    .unwrap();
    assert_eq!(store.host_fingerprint(), expected_spki_fp);

    // Generate real paired & unpaired client certificates with rcgen
    let paired_client = rcgen::generate_simple_self_signed(vec!["paired-client".into()]).unwrap();
    let paired_cert_der = paired_client.cert.der().to_vec();
    let paired_key_der = paired_client.signing_key.serialize_der();
    let paired_fp = piulink_linux_host::host_state::compute_cert_sha256_fingerprint(&paired_cert_der);

    let unpaired_client =
        rcgen::generate_simple_self_signed(vec!["unpaired-client".into()]).unwrap();
    let unpaired_cert_der = unpaired_client.cert.der().to_vec();
    let unpaired_key_der = unpaired_client.signing_key.serialize_der();

    // Pair only `paired_client` in HostStateStore (trusted requires host password)
    store.set_access_password_hash(Some("test-hash".to_string())).unwrap();
    store
        .upsert_device(PairedDevice {
            uuid: "client-mtls-1".to_string(),
            name: "Paired Client".to_string(),
            fingerprint: paired_fp,
            access_key_fingerprint: None,
            trusted: true,
            addresses: vec!["127.0.0.1".to_string()],
            transfer_token: None,
        })
        .unwrap();

    let displays = parse_xrandr_query(SAMPLE_XRANDR, false);
    let journal_path = paths.display_journal_file();
    let ssh_pending_path = paths.ssh_pending_file();
    let auth_keys_path = root.join("authorized_keys");

    let mut server = CompanionServer::start(
        "127.0.0.1:0".parse().unwrap(),
        CompanionServerConfig {
            host_fingerprint: store.host_fingerprint().to_string(),
            ssh_port: 2222,
            username: "linuxuser".to_string(),
            displays,
            allow_insecure_loopback: false,
            host_cert_pem: Some(store.tls_identity().cert_pem.clone()),
            host_key_pem: Some(store.tls_identity().key_pem.clone()),
            paired_fingerprints: store.paired_fingerprints(),
            selected_display_id: None,
            display_journal_path: Some(journal_path.clone()),
            ssh_pending_path: Some(ssh_pending_path.clone()),
            ssh_authorized_keys_path: Some(auth_keys_path.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    let addr = server.local_addr();

    // Marker 0x02 returns the canonical SPKI SHA-256 host fingerprint
    let mut s_fp = TcpStream::connect(addr).unwrap();
    s_fp.write_all(&[MARKER_FINGERPRINT]).unwrap();
    let mut got_fp = [0u8; 64];
    s_fp.read_exact(&mut got_fp).unwrap();
    let advertised_fp = std::str::from_utf8(&got_fp).unwrap();
    assert_eq!(advertised_fp, expected_spki_fp);

    // 1. Paired client cert -> GET /v1/displays returns 200 OK with real JSON inventory
    let resp_displays = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der.clone(),
        paired_key_der.clone(),
        "GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(
        resp_displays.starts_with("HTTP/1.1 200 OK"),
        "expected 200 OK, got: {resp_displays}"
    );
    let body_displays = resp_displays.split_once("\r\n\r\n").unwrap().1;
    let inv_before: CompanionInventory = serde_json::from_str(body_displays).unwrap();
    assert_eq!(inv_before.displays.len(), 2);
    assert_eq!(
        inv_before.selected_display().unwrap().device_id,
        "linux-x11-DP-0"
    );

    // 2. Paired client cert -> POST /v1/displays/select updates live display state & writes DisplayRestoreJournal
    let select_payload =
        r#"{"deviceId":"linux-x11-DP-2","exclusive":false,"width":1920,"height":1080}"#;
    let select_req = format!(
        "POST /v1/displays/select HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        select_payload.len(),
        select_payload
    );
    let resp_select = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der.clone(),
        paired_key_der.clone(),
        &select_req,
    );
    assert!(
        resp_select.starts_with("HTTP/1.1 200 OK"),
        "expected 200 OK, got: {resp_select}"
    );
    assert!(resp_select.contains("\"status\":\"ready\""));
    assert!(resp_select.contains("\"selectedDeviceId\":\"linux-x11-DP-2\""));
    assert!(resp_select.contains("\"journalWritten\":true"));
    assert_eq!(
        server.selected_display_id().as_deref(),
        Some("linux-x11-DP-2")
    );
    let journal = DisplayRestoreJournal::new(journal_path);
    assert!(journal.load_pending().is_some());

    // Subsequent GET /v1/displays reflects the newly selected display
    let resp_displays_after = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der.clone(),
        paired_key_der.clone(),
        "GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    let body_after = resp_displays_after.split_once("\r\n\r\n").unwrap().1;
    let inv_after: CompanionInventory = serde_json::from_str(body_after).unwrap();
    assert_eq!(
        inv_after.selected_display().unwrap().device_id,
        "linux-x11-DP-2"
    );

    // Paired client cert -> POST /v1/displays/lease, GET /v1/lock-state, GET /v1/ssh, POST /v1/ssh/authorize
    let resp_lease = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der.clone(),
        paired_key_der.clone(),
        "POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert!(resp_lease.starts_with("HTTP/1.1 200 OK"), "{resp_lease}");

    let resp_lock = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der.clone(),
        paired_key_der.clone(),
        "GET /v1/lock-state HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(resp_lock.starts_with("HTTP/1.1 200 OK"), "{resp_lock}");

    let resp_ssh = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der.clone(),
        paired_key_der.clone(),
        "GET /v1/ssh HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(resp_ssh.starts_with("HTTP/1.1 200 OK"), "{resp_ssh}");
    assert!(resp_ssh.contains("\"username\":\"linuxuser\""));

    let ssh_auth_body = r#"{"publicKey":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl mtls@piulink","device":"Paired Client"}"#;
    let ssh_auth_req = format!(
        "POST /v1/ssh/authorize HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        ssh_auth_body.len(),
        ssh_auth_body
    );
    let resp_ssh_auth = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der,
        paired_key_der,
        &ssh_auth_req,
    );
    assert!(
        resp_ssh_auth.starts_with("HTTP/1.1 200 OK"),
        "{resp_ssh_auth}"
    );
    assert!(resp_ssh_auth.contains("\"status\":\"pending\""));
    let ssh_mgr = SshApprovalManager::new(ssh_pending_path, auth_keys_path);
    assert!(ssh_mgr.pending().is_some());

    // 3. Unpaired client cert -> GET /v1/displays returns 403 paired_tls_required
    let resp_unpaired = mtls_http_request(
        addr,
        advertised_fp,
        unpaired_cert_der,
        unpaired_key_der,
        "GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(
        resp_unpaired.starts_with("HTTP/1.1 403 Forbidden"),
        "expected 403 Forbidden, got: {resp_unpaired}"
    );
    assert!(resp_unpaired.contains("paired_tls_required"));

    // 4. Plaintext TCP without --allow-insecure-loopback -> GET /v1/displays returns 403 paired_tls_required
    let mut s_plain = TcpStream::connect(addr).unwrap();
    s_plain
        .write_all(b"GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut plain_resp = String::new();
    s_plain.read_to_string(&mut plain_resp).unwrap();
    assert!(
        plain_resp.starts_with("HTTP/1.1 403 Forbidden"),
        "expected 403 Forbidden, got: {plain_resp}"
    );
    assert!(plain_resp.contains("paired_tls_required"));

    server.stop();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn corrupted_linux_state_files_recover_gracefully() {
    let root = temp_root("corrupt-recovery");
    let paths = XdgPaths::from_root(root.clone());
    std::fs::create_dir_all(&paths.state_dir).unwrap();

    for bad in ["", "{truncated", "not-json"] {
        std::fs::write(paths.host_state_file(), bad).unwrap();
        let store = HostStateStore::open(paths.clone())
            .expect("corrupted host-state.json must recover cleanly");
        assert_eq!(store.host_fingerprint().len(), 64);
        assert_eq!(store.data().invite.service_url, OFFICIAL_INVITE_SERVICE);

        std::fs::write(paths.microphone_state_file(), bad).unwrap();
        let mic = MicrophoneManager::open(paths.microphone_state_file())
            .expect("corrupted microphone-state.json must recover cleanly");
        assert!(!mic.state().sink_name.is_empty());

        std::fs::write(paths.ssh_pending_file(), bad).unwrap();
        let ssh = SshApprovalManager::new(paths.ssh_pending_file(), root.join("authorized_keys"));
        assert!(ssh.pending().is_none());

        std::fs::write(paths.display_journal_file(), bad).unwrap();
        let journal = DisplayRestoreJournal::new(paths.display_journal_file());
        assert!(journal.load_pending().is_none());
        assert!(!journal.repair_desktop().unwrap().had_pending_journal);
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ssh_key_comment_accepts_user_at_host_plus_and_auto_unlock_prefers_graphical_session() {
    let key_with_plus = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl user@host.local+1";
    let fp = compute_openssh_fingerprint(key_with_plus)
        .expect("standard user@host.local+1 SSH key comment must be accepted");
    assert!(fp.starts_with("SHA256:"));

    let sessions = [
        ("12", "tty", "active", true),
        ("2", "wayland", "active", false),
    ];
    let picked = piulink_linux_host::auto_unlock::select_graphical_session_id(&sessions, Some("12"));
    assert_eq!(picked.as_deref(), Some("2"));

    // Orphaned PulseAudio/PipeWire module sweep detection
    let modules = "\
10\tmodule-null-sink\tsink_name=piulink_desktop\n\
11\tmodule-null-sink\tsink_name=piulink_mic_4242\n\
12\tmodule-remap-source\tmaster=piulink_mic_4242.monitor source_name=piulink_mic_source_4242\n\
13\tmodule-null-sink\tsink_name=user_custom_sink\n";
    let sweep = piulink_linux_host::microphone::plan_sweep_orphaned_modules(modules);
    assert_eq!(sweep.len(), 3);
    assert_eq!(sweep[0].args, vec!["unload-module", "10"]);
    assert_eq!(sweep[1].args, vec!["unload-module", "11"]);
    assert_eq!(sweep[2].args, vec!["unload-module", "12"]);
    assert!(piulink_linux_host::microphone::is_piulink_virtual_audio_device("piulink_desktop"));
    assert!(piulink_linux_host::microphone::is_piulink_virtual_audio_device("piulink_mic_source_4242"));
    assert!(!piulink_linux_host::microphone::is_piulink_virtual_audio_device("alsa_output.pci-0000"));
}

#[test]
fn companion_per_peer_limiter_null_exclusive_and_same_owner_lease_supersede() {
    use piulink_linux_host::companion::{
        PeerConnectionLimiter, MAX_CONNECTIONS_PER_PEER,
    };
    use piulink_linux_host::host_state::compute_cert_sha256_fingerprint;
    use std::net::IpAddr;

    // 1. Unit check PeerConnectionLimiter (IPv4 + IPv4-mapped IPv6 sharing one cap)
    let limiter = PeerConnectionLimiter::new(MAX_CONNECTIONS_PER_PEER);
    let attacker: IpAddr = "192.0.2.10".parse().unwrap();
    let mapped: IpAddr = "::ffff:192.0.2.10".parse().unwrap();
    let other: IpAddr = "192.0.2.11".parse().unwrap();
    let mut guards = Vec::new();
    for _ in 0..MAX_CONNECTIONS_PER_PEER {
        guards.push(limiter.try_acquire(attacker).unwrap());
    }
    assert!(limiter.try_acquire(attacker).is_none());
    assert!(limiter.try_acquire(mapped).is_none());
    let other_guard = limiter.try_acquire(other).unwrap();
    drop(guards);
    assert_eq!(limiter.active_for(attacker), 0);
    drop(other_guard);

    // 2. Live mTLS test: explicit null exclusive, same-owner lease supersede, and other-owner 409 stream_active
    let root = temp_root("mtls-lease");
    let paths = XdgPaths::from_root(root.clone());
    let store = HostStateStore::open(paths).unwrap();
    let client_a = rcgen::generate_simple_self_signed(vec!["client-a".into()]).unwrap();
    let cert_a = client_a.cert.der().to_vec();
    let key_a = client_a.signing_key.serialize_der();
    let client_b = rcgen::generate_simple_self_signed(vec!["client-b".into()]).unwrap();
    let cert_b = client_b.cert.der().to_vec();
    let key_b = client_b.signing_key.serialize_der();
    let fp_a = compute_cert_sha256_fingerprint(&cert_a);
    let fp_b = compute_cert_sha256_fingerprint(&cert_b);
    let displays = parse_xrandr_query(SAMPLE_XRANDR, false);

    let mut server = CompanionServer::start(
        "127.0.0.1:0".parse().unwrap(),
        CompanionServerConfig {
            host_fingerprint: store.host_fingerprint().to_string(),
            ssh_port: 22,
            username: "linuxuser".to_string(),
            displays,
            allow_insecure_loopback: false,
            host_cert_pem: Some(store.tls_identity().cert_pem.clone()),
            host_key_pem: Some(store.tls_identity().key_pem.clone()),
            paired_fingerprints: vec![fp_a, fp_b],
            selected_display_id: None,
            display_journal_path: None,
            ssh_pending_path: None,
            ssh_authorized_keys_path: None,
            ..Default::default()
        },
    )
    .unwrap();
    let addr = server.local_addr();
    let host_fp = store.host_fingerprint();

    // Explicit `"exclusive": null` succeeds for owner A
    let body_null = r#"{"deviceId":"linux-x11-DP-2","exclusive":null,"width":1920,"height":1080}"#;
    let req_null = format!(
        "POST /v1/displays/select HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        body_null.len(),
        body_null
    );
    let r1 = mtls_http_request(addr, host_fp, cert_a.clone(), key_a.clone(), &req_null);
    assert!(r1.starts_with("HTTP/1.1 200 OK"), "{r1}");

    // Same owner A retrying supersedes its own stale lease
    let r2 = mtls_http_request(addr, host_fp, cert_a.clone(), key_a.clone(), &req_null);
    assert!(r2.starts_with("HTTP/1.1 200 OK"), "{r2}");

    // Different owner B gets 409 stream_active
    let r3 = mtls_http_request(addr, host_fp, cert_b.clone(), key_b.clone(), &req_null);
    assert!(r3.starts_with("HTTP/1.1 409 Conflict"), "{r3}");
    assert!(r3.contains("stream_active"), "{r3}");

    // Owner A keepalive extends TTL and keeps owner B blocked with 409
    let keepalive_body = r#"{"action":"keepalive"}"#;
    let keepalive_req = format!(
        "POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        keepalive_body.len(),
        keepalive_body
    );
    let r_ka = mtls_http_request(addr, host_fp, cert_a.clone(), key_a.clone(), &keepalive_req);
    assert!(r_ka.starts_with("HTTP/1.1 200 OK"), "{r_ka}");
    let r_still_busy = mtls_http_request(addr, host_fp, cert_b.clone(), key_b.clone(), &req_null);
    assert!(r_still_busy.starts_with("HTTP/1.1 409 Conflict"), "{r_still_busy}");

    // Owner A releases lease ("release") -> owner B succeeds
    let release_body = r#"{"action":"release"}"#;
    let release_req = format!(
        "POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        release_body.len(),
        release_body
    );
    let r_release = mtls_http_request(addr, host_fp, cert_a.clone(), key_a.clone(), &release_req);
    assert!(r_release.starts_with("HTTP/1.1 200 OK"), "{r_release}");

    let r4 = mtls_http_request(addr, host_fp, cert_b.clone(), key_b.clone(), &req_null);
    assert!(r4.starts_with("HTTP/1.1 200 OK"), "{r4}");

    // Owner B aborts lease ("abort") -> owner A succeeds
    let abort_body = r#"{"action":"abort"}"#;
    let abort_req = format!(
        "POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        abort_body.len(),
        abort_body
    );
    let r_abort = mtls_http_request(addr, host_fp, cert_b, key_b, &abort_req);
    assert!(r_abort.starts_with("HTTP/1.1 200 OK"), "{r_abort}");

    let r5 = mtls_http_request(addr, host_fp, cert_a, key_a, &req_null);
    assert!(r5.starts_with("HTTP/1.1 200 OK"), "{r5}");

    server.stop();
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
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), OFFICIAL_INVITE_SERVICE);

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
    let blocked_change = run_cli(&["invite-service", "official"]);
    assert!(!blocked_change.status.success());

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
    assert_eq!(String::from_utf8_lossy(&reset.stdout).trim(), OFFICIAL_INVITE_SERVICE);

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
    let ctrl = SunshineController::new(root.join("config/sunshine/sunshine.conf"), root.join("engine-auth"));
    ctrl.write_engine_auth("piulink", "retained-test-credential").unwrap();
    let (u, p) = ctrl.read_engine_auth().unwrap();
    assert_eq!(u, "piulink");
    assert_eq!(p, "retained-test-credential");
    let plan = SunshineController::plan_stream_host_launch(
        "piulink-stream-host",
        &root.join("config/sunshine"),
        48989,
        "PiuLink Linux Test",
    );
    assert!(!plan.args.iter().any(|a| a.contains("retained-test-credential")));

    let _ = std::fs::remove_dir_all(&root);
}



