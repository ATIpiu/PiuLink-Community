use crate::common::temp_root;
use piulink_linux_host::auto_unlock::{
    is_valid_credential, parse_gdbus_screensaver_active, parse_locked_hint, plan_idle_inhibitor,
    plan_loginctl_lock_query, plan_loginctl_unlock, AutoUnlockController, UnlockTriggerStatus,
};
use piulink_linux_host::display::DisplayRestoreJournal;
use piulink_linux_host::host_state::{
    is_valid_custom_port, HostStateStore, PairedDevice, XdgPaths, DEFAULT_HTTP_PORT,
};
use piulink_linux_host::invite::{normalize_service_url, InviteManager, OFFICIAL_INVITE_SERVICE};
use piulink_linux_host::microphone::{parse_pactl_short_sources, MicrophoneManager};
use piulink_linux_host::ssh_approval::{compute_openssh_fingerprint, SshApprovalManager};
use piulink_linux_host::host_control::{LifecycleAction, HostEngineConfig, HostController};
use std::time::{Duration, Instant};
use uuid::Uuid;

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
    let host_id_part = id_str.split('.').next().unwrap_or(id_str);
    assert_eq!(host_id_part, store.host_id());
    assert!(Uuid::parse_str(host_id_part).is_ok());
    InviteManager::disable(&mut store).unwrap();

    InviteManager::set_service(&mut store, "https://relay.example.com").unwrap();
    let (link1, reg1) = InviteManager::enable(&mut store).unwrap();
    assert!(link1.starts_with("https://relay.example.com/piulink/join#"));
    assert_eq!(reg1.service_url, "https://relay.example.com/piulink/");
    assert_eq!(reg1.ttl_secs, 90);

    // Switching back to official while active is allowed in multi-server mode; re-set custom before rotate
    InviteManager::set_service(&mut store, "https://relay.example.com").unwrap();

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
    let conf_path = root.join("host.conf");
    let auth_path = root.join("engine-auth");

    std::fs::write(&conf_path, "# comment\nencoder = vaapi\nport = 48989\n").unwrap();
    let ctrl = HostController::new(conf_path.clone(), auth_path);
    let cfg = ctrl.read_config().unwrap();
    assert_eq!(cfg.get("encoder"), Some("vaapi"));
    assert_eq!(cfg.configured_port(), 48989);

    let updated = ctrl.persist_port(Some(49200)).unwrap();
    assert_eq!(updated, 49200);

    let reloaded = HostEngineConfig::load(&conf_path).unwrap();
    assert_eq!(reloaded.configured_port(), 49200);
    assert_eq!(reloaded.get("encoder"), Some("vaapi"));

    ctrl.write_engine_auth("piulink", "secret123").unwrap();
    assert_eq!(
        ctrl.read_engine_auth().unwrap(),
        ("piulink".to_string(), "secret123".to_string())
    );

    let restart = HostController::plan_systemd_action(LifecycleAction::Restart);
    assert_eq!(restart.program, "systemctl");
    assert_eq!(restart.args, vec!["--user", "restart", "piulink-host.service"]);

    let _ = std::fs::remove_dir_all(&root);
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

    // HostEngineConfig preserves comments & rejects newline injection
    let conf_path = root.join("host.conf");
    std::fs::write(&conf_path, "# keep this comment\nencoder = vaapi\nport = 48989\n").unwrap();
    let ctrl = HostController::new(conf_path.clone(), root.join("engine-auth"));
    ctrl.persist_port(Some(49300)).unwrap();
    let rendered = std::fs::read_to_string(&conf_path).unwrap();
    assert!(rendered.contains("# keep this comment"));
    assert!(rendered.contains("port = 49300"));
    assert!(ctrl.write_engine_auth("user\ninjected", "pass").is_err());

    let mut cfg = HostEngineConfig::default();
    assert!(cfg.set("key", "val\ninjected").is_err());

    // gdbus parser rejects false positives
    assert!(!parse_gdbus_screensaver_active("Error: not true"));
    assert!(parse_gdbus_screensaver_active(" (true,) \n"));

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
