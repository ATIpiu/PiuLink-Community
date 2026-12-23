use piulink_settings::*;
use serde_json::json;
use std::fs;
use tempfile::TempDir;

#[test]
fn schema_roundtrip_full_document_and_embedded_schema_json() {
    // Embedded JSON schema is valid JSON with expected $id and title.
    let schema_val: serde_json::Value =
        serde_json::from_str(SCHEMA_V2_JSON).expect("embedded schema json must parse");
    assert_eq!(
        schema_val["$id"],
        "https://piulink.org/schemas/settings-v2.schema.json"
    );

    let mut doc = SettingsDocument::new_full();
    let client = doc.client.as_mut().unwrap();
    client.global.theme = Theme::Light;
    client.global.hud_mode = HudMode::Detailed;
    client.global.perf_overlay.items = vec!["fps".into(), "rtt".into()];
    client.presets.shortcut_bars.push(json!({
        "id": "work-mac",
        "items": [{"label": "Spotlight", "vk": 32}]
    }));

    let mut host_a = ControlledHostEntry::new("host-aaa", "Workstation 5090D");
    host_a.pair_state = PairState::Paired;
    host_a.routing.local_address = Some("192.168.1.50".into());
    host_a.settings.video = Some(VideoProfile {
        resolution: Some("3840x2160".into()),
        fps: Some(120),
        enable_hdr: Some(true),
        ..Default::default()
    });
    client.hosts.push(host_a);

    let host = doc.host.as_mut().unwrap();
    host.global.host_name = "Studio-PC".into();
    host.global.encoder.backend = EncoderBackend::Nvenc;
    host.client_policies.push(ClientPolicyEntry {
        client_uuid: "client-ipad-1".into(),
        cert_fingerprint: "sha256:abcdef".into(),
        name: "iPad Pro".into(),
        trusted: true,
        last_connected: Some("2026-12-23T00:00:00Z".into()),
        permissions: ClientPermissions {
            allow_ssh_terminal: false,
            ..Default::default()
        },
        remembered_virtual_display: RememberedVirtualDisplay {
            width: 2732,
            height: 2048,
            fps: 120,
            scale_percent: 200,
            prefer_super_screen: true,
        },
    });
    host.apps.push(json!({"id": "desktop", "name": "Desktop"}));

    doc.validate().expect("full document must validate");

    let serialized = serde_json::to_string_pretty(&doc).expect("serialize");
    let decoded: SettingsDocument = serde_json::from_str(&serialized).expect("deserialize");
    assert_eq!(doc, decoded);

    // Sparse serialization check: unset fields in host_a.settings.video must not be emitted.
    let val: serde_json::Value = serde_json::from_str(&serialized).unwrap();
    let host_a_video = &val["client"]["hosts"][0]["settings"]["video"];
    assert_eq!(host_a_video["resolution"], "3840x2160");
    assert_eq!(host_a_video["fps"], 120);
    assert!(host_a_video.get("bitrateKbps").is_none());
    assert!(val["client"]["hosts"][0]["settings"].get("audio").is_none());
}

#[test]
fn schema_rejects_unknown_fields_and_invalid_ranges() {
    let bad_unknown = r#"{"schemaVersion": 2, "revision": 0, "unexpectedField": true}"#;
    assert!(serde_json::from_str::<SettingsDocument>(bad_unknown).is_err());

    let mut bad_ver = SettingsDocument::new_client_only();
    bad_ver.schema_version = 1;
    assert!(matches!(
        bad_ver.validate(),
        Err(SettingsError::UnsupportedSchemaVersion {
            found: 1,
            expected: 2
        })
    ));

    let mut bad_fps = SettingsDocument::new_client_only();
    bad_fps.client.as_mut().unwrap().defaults.video = Some(VideoProfile {
        fps: Some(999),
        ..Default::default()
    });
    assert!(matches!(bad_fps.validate(), Err(SettingsError::Validation(_))));

    let mut dup_host = SettingsDocument::new_client_only();
    dup_host
        .client
        .as_mut()
        .unwrap()
        .hosts
        .push(ControlledHostEntry::new("same-id", "A"));
    dup_host
        .client
        .as_mut()
        .unwrap()
        .hosts
        .push(ControlledHostEntry::new("same-id", "B"));
    assert!(matches!(
        dup_host.validate(),
        Err(SettingsError::Validation(_))
    ));
}

#[test]
fn sparse_merge_engine_and_multi_host_isolation() {
    let mut doc = SettingsDocument::new_client_only();
    let client = doc.client.as_mut().unwrap();

    // Base template (client.defaults): 2560x1440 @ 90fps, 30 Mbps, WAN override 1280x720 @ 30fps / 8 Mbps
    client.defaults.video = Some(VideoProfile {
        resolution: Some("2560x1440".into()),
        fps: Some(90),
        bitrate_kbps: Some(30_000),
        wan_override: Some(WanOverride {
            enabled: Some(true),
            resolution: Some("1280x720".into()),
            fps: Some(30),
            bitrate_kbps: Some(8_000),
        }),
        ..Default::default()
    });

    // Host A: 4K120 HDR physical desktop
    let mut host_a = ControlledHostEntry::new("host-a", "Gaming 5090D");
    host_a.settings.video = Some(VideoProfile {
        resolution: Some("3840x2160".into()),
        fps: Some(120),
        enable_hdr: Some(true),
        ..Default::default()
    });
    client.hosts.push(host_a);

    // Host B: inherits defaults initially
    let host_b = ControlledHostEntry::new("host-b", "Headless Office Server");
    client.hosts.push(host_b);

    // Simulate in-stream toolbar edit on Host B: lower bitrate, turn on privacyScreenOff & lockOnDisconnect
    client
        .patch_host_settings("host-b", |s| {
            s.video.get_or_insert_with(Default::default).bitrate_kbps = Some(10_000);
            let disp = s
                .host_display_and_session
                .get_or_insert_with(Default::default);
            disp.privacy_screen_off = Some(true);
            disp.lock_on_disconnect = Some(true);
        })
        .expect("patch host-b");

    // Verify client.defaults and Host A were NOT polluted.
    assert_eq!(
        client.defaults.video.as_ref().unwrap().bitrate_kbps,
        Some(30_000)
    );
    assert!(client.defaults.host_display_and_session.is_none());

    let eff_a_lan = resolve_for_host(client, "host-a", NetworkRouteKind::Lan).unwrap();
    assert_eq!(eff_a_lan.video.resolution, "3840x2160");
    assert_eq!(eff_a_lan.video.fps, 120);
    assert_eq!(eff_a_lan.video.bitrate_kbps, 30_000); // inherited from defaults
    assert!(eff_a_lan.video.enable_hdr);
    assert!(!eff_a_lan.host_display_and_session.privacy_screen_off);
    assert!(!eff_a_lan.host_display_and_session.lock_on_disconnect);

    let eff_b_lan = resolve_for_host(client, "host-b", NetworkRouteKind::Lan).unwrap();
    assert_eq!(eff_b_lan.video.resolution, "2560x1440"); // inherited from defaults
    assert_eq!(eff_b_lan.video.fps, 90); // inherited from defaults
    assert_eq!(eff_b_lan.video.bitrate_kbps, 10_000); // overridden on host-b
    assert!(!eff_b_lan.video.enable_hdr); // schema default
    assert!(eff_b_lan.host_display_and_session.privacy_screen_off);
    assert!(eff_b_lan.host_display_and_session.lock_on_disconnect);

    // On WAN / P2P routes, WanOverride applies on top of resolved profile.
    let eff_a_wan = resolve_for_host(client, "host-a", NetworkRouteKind::Wan).unwrap();
    assert_eq!(eff_a_wan.video.resolution, "1280x720");
    assert_eq!(eff_a_wan.video.fps, 30);
    assert_eq!(eff_a_wan.video.bitrate_kbps, 8_000);

    let eff_b_p2p = resolve_for_host(client, "host-b", NetworkRouteKind::P2p).unwrap();
    assert_eq!(eff_b_p2p.video.resolution, "1280x720");
    assert_eq!(eff_b_p2p.video.fps, 30);
    assert_eq!(eff_b_p2p.video.bitrate_kbps, 8_000);
}

#[test]
fn atomic_store_cas_conflict_and_bak_recovery() {
    let dir = TempDir::new().unwrap();
    let primary = dir.path().join("settings.json");
    let store = SettingsStore::at_path(PrivilegeScope::UserClient, primary.clone());

    // Initial load on empty dir returns default at revision 0.
    let (mut doc, status) = store.load_with_status().unwrap();
    assert_eq!(status, LoadStatus::InitializedDefault);
    assert_eq!(doc.revision, 0);

    // Commit rev 0 -> 1
    doc.client
        .as_mut()
        .unwrap()
        .hosts
        .push(ControlledHostEntry::new("h1", "PC-1"));
    let rev1 = store.save_cas(&mut doc, 0).unwrap();
    assert_eq!(rev1, 1);
    assert_eq!(doc.revision, 1);
    assert!(doc.updated_at.is_some());
    assert!(store.paths().primary.exists());
    assert!(store.paths().lock.exists());
    assert!(!store.paths().backup.exists()); // No prior primary on first save

    // Commit rev 1 -> 2 via patch_host; rolling .bak should now hold rev 1!
    let doc2 = store
        .patch_host("h1", 1, |s| {
            s.video.get_or_insert_with(Default::default).fps = Some(144);
        })
        .unwrap();
    assert_eq!(doc2.revision, 2);
    assert!(store.paths().backup.exists());

    let bak_doc: SettingsDocument =
        serde_json::from_slice(&fs::read(&store.paths().backup).unwrap()).unwrap();
    assert_eq!(bak_doc.revision, 1);

    // Stale CAS write with expected_revision=1 must fail with RevisionConflict.
    let mut stale = doc.clone();
    let err = store.save_cas(&mut stale, 1).unwrap_err();
    assert!(matches!(
        err,
        SettingsError::RevisionConflict {
            expected: 1,
            actual: 2
        }
    ));

    // Simulate power loss truncating primary to 0 bytes -> load recovers from .bak (rev 1).
    fs::write(&primary, b"").unwrap();
    let (recovered, status) = store.load_with_status().unwrap();
    assert_eq!(status, LoadStatus::RecoveredFromBackup);
    assert_eq!(recovered.revision, 1);
    assert_eq!(recovered.client.as_ref().unwrap().hosts[0].host_uuid, "h1");

    // Corrupt primary must NOT overwrite valid .bak during recovery save.
    let mut next_doc = recovered.clone();
    next_doc.client.as_mut().unwrap().global.theme = Theme::Light;
    let rev_after = store.save_cas(&mut next_doc, 1).unwrap();
    assert_eq!(rev_after, 2);
    let still_valid_bak: SettingsDocument =
        serde_json::from_slice(&fs::read(&store.paths().backup).unwrap()).unwrap();
    assert_eq!(still_valid_bak.revision, 1);
}

#[test]
fn suite_privilege_boundary_paths() {
    let suite = SuitePrivilegePaths::detect().expect("default OS paths must be distinct");
    assert_eq!(suite.client.scope, PrivilegeScope::UserClient);
    assert_eq!(suite.host.scope, PrivilegeScope::ServiceHost);
    assert_ne!(suite.client.primary, suite.host.primary);

    let dir = TempDir::new().unwrap();
    let same = dir.path().join("settings.json");
    let collision = SuitePrivilegePaths::new(
        SettingsFilePaths::from_primary(PrivilegeScope::UserClient, same.clone()),
        SettingsFilePaths::from_primary(PrivilegeScope::ServiceHost, same),
    );
    assert!(matches!(
        collision,
        Err(SettingsError::PrivilegeBoundaryViolation { .. })
    ));

    let mobile = SettingsFilePaths::mobile_client(dir.path());
    assert!(mobile.primary.ends_with("piulink/settings.json") || mobile.primary.ends_with(r"piulink\settings.json"));
}

#[test]
fn legacy_migration_all_sources_and_secret_extraction() {
    let dir = TempDir::new().unwrap();

    let default_stream_path = dir.path().join("default-stream-settings.json");
    fs::write(
        &default_stream_path,
        r#"{
            "resolution": "2560x1440",
            "framesPerSecond": 120,
            "bitrateKbps": 45000,
            "autoBitrate": true,
            "autoBitratePreference": "quality",
            "videoCodec": "hevc",
            "displayMode": "borderless",
            "audioConfiguration": "5.1",
            "enableHdr": true,
            "desktopMouseMode": true,
            "playAudioOnHost": false,
            "enableVsync": true,
            "shareClipboard": true
        }"#,
    )
    .unwrap();

    let ui_prefs_path = dir.path().join("ui-prefs.json");
    fs::write(
        &ui_prefs_path,
        r#"{
            "language": "zh-CN",
            "theme": "light",
            "rendezvousServers": ["https://custom.example.com:8443/piulink/"],
            "smartSuperScreen": true,
            "privacyScreen": true,
            "lockOnDisconnect": true,
            "captureSystemKeys": false
        }"#,
    )
    .unwrap();

    let hosts_path = dir.path().join("hosts.json");
    fs::write(
        &hosts_path,
        r#"[
            {
                "id": "win-host-1",
                "name": "Living Room PC",
                "address": "192.168.1.88",
                "macAddress": "AA:BB:CC:DD:EE:FF",
                "displayId": "\\\\.\\DISPLAY2",
                "inviteLink": "https://atipiu.org:8443/piulink/#room123.SUPERSECRET",
                "recentApplications": [{"id": "desktop"}],
                "streamSettings": {
                    "resolution": "3840x2160",
                    "framesPerSecond": 60,
                    "bitrateKbps": 60000,
                    "videoCodec": "av1"
                }
            },
            {
                "uuid": "shared-host-2",
                "name": "Linux Dev Box",
                "remark": "Office",
                "localAddress": "10.0.0.12",
                "httpPort": 48989,
                "httpsPort": 48984,
                "pairState": "paired",
                "serverCertPem": "-----BEGIN CERTIFICATE-----\nFAKE\n-----END CERTIFICATE-----",
                "lastSeenEpochMs": 1700000000000
            }
        ]"#,
    )
    .unwrap();

    let host_prefs_path = dir.path().join("host-prefs.json");
    fs::write(
        &host_prefs_path,
        r#"{
            "autoStart": true,
            "silentStart": true,
            "recoverWindows": true,
            "sessionGuardian": true,
            "autoUnlockAgent": false,
            "exclusiveDisplay": true,
            "smartDisplay": true,
            "staticLowHz": true,
            "language": "en-US",
            "publicEnabled": true,
            "fileInbox": "D:\\Inbox"
        }"#,
    )
    .unwrap();

    let sources = LegacyConfigSources {
        hosts_json: Some(hosts_path.clone()),
        default_stream_settings_json: Some(default_stream_path),
        host_prefs_json: Some(host_prefs_path),
        ui_prefs_json: Some(ui_prefs_path),
    };

    let (doc, report) = migrate_legacy_files(&sources).expect("migration must succeed");
    assert_eq!(report.migrated_sources.len(), 4);

    // Secrets extracted into S-Vault report and NOT left in raw JSON.
    assert_eq!(report.extracted_secrets.len(), 2);
    let raw_json = serde_json::to_string(&doc).unwrap();
    assert!(!raw_json.contains("SUPERSECRET"));
    assert!(!raw_json.contains("BEGIN CERTIFICATE"));

    // G-Client migrated from ui-prefs.json
    let client = doc.client.as_ref().unwrap();
    assert_eq!(client.global.language, "zh-CN");
    assert_eq!(client.global.theme, Theme::Light);
    assert_eq!(
        client.global.rendezvous_servers,
        vec!["https://custom.example.com:8443/piulink/"]
    );

    // H-Profile defaults merged from default-stream-settings.json + ui-prefs.json
    assert_eq!(
        client.defaults.video.as_ref().unwrap().resolution.as_deref(),
        Some("2560x1440")
    );
    assert_eq!(client.defaults.video.as_ref().unwrap().fps, Some(120));
    assert_eq!(
        client
            .defaults
            .host_display_and_session
            .as_ref()
            .unwrap()
            .prefer_display_mode,
        Some(PreferDisplayMode::SuperScreen)
    );
    assert_eq!(
        client
            .defaults
            .host_display_and_session
            .as_ref()
            .unwrap()
            .privacy_screen_off,
        Some(true)
    );
    assert_eq!(
        client
            .defaults
            .input
            .as_ref()
            .unwrap()
            .capture_system_keys,
        Some(CaptureSystemKeys::Never)
    );

    // Hosts migrated cleanly with per-host settings & vaultRefs
    let h1 = client.find_host("win-host-1").unwrap();
    assert_eq!(h1.routing.manual_address.as_deref(), Some("192.168.1.88"));
    assert_eq!(
        h1.settings.video.as_ref().unwrap().codec,
        Some(VideoCodec::Av1)
    );
    assert_eq!(
        h1.settings
            .host_display_and_session
            .as_ref()
            .unwrap()
            .target_display_id
            .as_deref(),
        Some("\\\\.\\DISPLAY2")
    );
    assert!(h1.vault_refs.invite_ticket_vault_key.is_some());
    assert_eq!(h1.app_catalog_prefs.recent_app_ids, vec!["desktop"]);

    let h2 = client.find_host("shared-host-2").unwrap();
    assert_eq!(h2.pair_state, PairState::Paired);
    assert_eq!(h2.remark, "Office");
    assert!(h2.vault_refs.pinned_server_cert_sha256.is_some());

    // G-Host migrated from host-prefs.json + warning for exclusiveDisplay
    let host = doc.host.as_ref().unwrap();
    assert!(host.global.service.silent_start);
    assert!(!host.global.service.auto_unlock_enabled);
    assert_eq!(host.global.service.language, "en-US");
    assert!(host.global.capture_and_display.static_low_hz);
    assert!(host.global.public_direct_enabled);
    assert_eq!(host.global.file_transfer.inbox_dir, r"D:\Inbox");
    assert!(report
        .warnings
        .iter()
        .any(|w| w.contains("exclusiveDisplay")));

    // Idempotent archive rename
    let archived = archive_migrated_file(&hosts_path).unwrap();
    assert!(archived.exists());
    assert!(!hosts_path.exists());
    let archived_again = archive_migrated_file(&hosts_path).unwrap();
    assert_eq!(archived, archived_again);
}

#[test]
fn atomic_store_recovers_from_invalid_json_and_missing_primary() {
    let dir = TempDir::new().unwrap();
    let primary = dir.path().join("host-settings.json");
    let store = SettingsStore::at_path(PrivilegeScope::ServiceHost, primary.clone());

    let (mut doc, status) = store.load_with_status().unwrap();
    assert_eq!(status, LoadStatus::InitializedDefault);
    assert!(doc.host.is_some());
    assert!(doc.client.is_none());

    doc.host.as_mut().unwrap().global.host_name = "Rev1-Host".into();
    store.save_cas(&mut doc, 0).unwrap();

    doc.host.as_mut().unwrap().global.host_name = "Rev2-Host".into();
    store.save_cas(&mut doc, 1).unwrap();

    // Corrupt primary with truncated/invalid JSON -> recovers Rev1 from .bak
    fs::write(&primary, b"{ \"schemaVersion\": 2, \"revis").unwrap();
    let (rec, status) = store.load_with_status().unwrap();
    assert_eq!(status, LoadStatus::RecoveredFromBackup);
    assert_eq!(rec.revision, 1);
    assert_eq!(rec.host.as_ref().unwrap().global.host_name, "Rev1-Host");

    // Remove primary completely -> still recovers Rev1 from .bak
    fs::remove_file(&primary).unwrap();
    let (rec2, status2) = store.load_with_status().unwrap();
    assert_eq!(status2, LoadStatus::RecoveredFromBackup);
    assert_eq!(rec2.revision, 1);
}

#[test]
fn resolve_unknown_host_and_duplicate_client_policy_validation() {
    let doc = SettingsDocument::new_client_only();
    let err = resolve_for_host(
        doc.client_ref().unwrap(),
        "non-existent",
        NetworkRouteKind::Lan,
    )
    .unwrap_err();
    assert!(matches!(err, SettingsError::HostNotFound(id) if id == "non-existent"));

    let mut host_doc = SettingsDocument::new_host_only();
    let host = host_doc.host.as_mut().unwrap();
    let policy = ClientPolicyEntry {
        client_uuid: "dup-client".into(),
        cert_fingerprint: "fp1".into(),
        name: "Phone".into(),
        trusted: true,
        last_connected: None,
        permissions: ClientPermissions::default(),
        remembered_virtual_display: RememberedVirtualDisplay::default(),
    };
    host.client_policies.push(policy.clone());
    host.client_policies.push(policy);
    assert!(matches!(
        host_doc.validate(),
        Err(SettingsError::Validation(_))
    ));
}

