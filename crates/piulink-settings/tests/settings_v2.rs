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
        linux_stream_prefs_json: None,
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
    let fp = h2
        .vault_refs
        .pinned_server_cert_sha256
        .as_deref()
        .expect("valid PEM must produce real DER SHA-256 hex");
    assert_eq!(fp.len(), 64);
    assert!(fp.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    assert!(!fp.contains("piulink.host."));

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

#[test]
fn migrate_b316_match_host_surround_and_pem_sha256_fingerprint() {
    // "YWJj" is base64("abc"), whose NIST SHA-256 is ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad.
    let hosts_raw = r#"[
        {
            "uuid": "h-good-pem",
            "name": "Good PEM Host",
            "serverCertPem": "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----",
            "streamSettings": {
                "resolution": "match_host",
                "audioConfiguration": "5.1-surround"
            }
        },
        {
            "uuid": "h-bad-pem",
            "name": "Bad PEM Host",
            "serverCertPem": "not-a-valid-certificate",
            "streamSettings": {
                "resolution": "1920x1080",
                "audioConfiguration": "7.1-surround"
            }
        }
    ]"#;

    let mut doc = SettingsDocument::new_client_only();
    let mut report = MigrationReport::default();
    migrate_legacy_hosts_json(hosts_raw, &mut doc, &mut report).expect("migrate hosts");
    doc.validate().expect("migrated doc must validate");

    let client = doc.client_ref().unwrap();
    let h_good = client.find_host("h-good-pem").unwrap();
    assert_eq!(
        h_good.vault_refs.pinned_server_cert_sha256.as_deref(),
        Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    assert_eq!(
        h_good.settings.video.as_ref().unwrap().resolution_mode,
        Some(ResolutionMode::MatchHost)
    );
    assert!(h_good.settings.video.as_ref().unwrap().resolution.is_none());
    assert_eq!(
        h_good.settings.audio.as_ref().unwrap().channels,
        Some(AudioChannels::Surround51)
    );

    let h_bad = client.find_host("h-bad-pem").unwrap();
    assert!(h_bad.vault_refs.pinned_server_cert_sha256.is_none());
    assert_eq!(
        h_bad.settings.audio.as_ref().unwrap().channels,
        Some(AudioChannels::Surround71)
    );
    assert!(report
        .warnings
        .iter()
        .any(|w| w.contains("h-bad-pem") && w.contains("serverCertPem")));
}

#[test]
fn migrate_b316_windows_stream_extras_and_warnings() {
    let default_raw = r#"{
        "resolution": "1920x1080",
        "showPerformanceOverlay": true,
        "hudMode": "detailed",
        "lastActiveHudMode": "simple",
        "contentAdaptive": true,
        "muteOnFocusLoss": true,
        "clipboardPrivacyFilter": false,
        "showVirtualGamepad": true
    }"#;

    let mut doc = SettingsDocument::new_client_only();
    let mut report = MigrationReport::default();
    migrate_legacy_default_stream_settings_json(default_raw, &mut doc, &mut report).unwrap();
    doc.validate().unwrap();

    let client = doc.client_ref().unwrap();
    assert_eq!(client.global.hud_mode, HudMode::Detailed);
    assert!(client.global.mute_on_focus_loss);
    assert!(!client.global.clipboard_privacy_filter);
    assert_eq!(
        client
            .defaults
            .bound_presets
            .as_ref()
            .unwrap()
            .show_onscreen_controls,
        Some(true)
    );
    assert!(report.warnings.iter().any(|w| w.contains("lastActiveHudMode")));
    assert!(report.warnings.iter().any(|w| w.contains("contentAdaptive")));

    // Per-host streamSettings with global-only StreamExtras must emit warnings rather than silently dropping.
    let hosts_raw = r#"[{
        "id": "h-extras",
        "name": "Extras Host",
        "streamSettings": {
            "showPerformanceOverlay": true,
            "muteOnFocusLoss": true,
            "showVirtualGamepad": true
        }
    }]"#;
    let mut host_report = MigrationReport::default();
    migrate_legacy_hosts_json(hosts_raw, &mut doc, &mut host_report).unwrap();
    assert_eq!(
        doc.client_ref()
            .unwrap()
            .find_host("h-extras")
            .unwrap()
            .settings
            .bound_presets
            .as_ref()
            .unwrap()
            .show_onscreen_controls,
        Some(true)
    );
    assert!(host_report
        .warnings
        .iter()
        .any(|w| w.contains("hudMode/showPerformanceOverlay")));
    assert!(host_report
        .warnings
        .iter()
        .any(|w| w.contains("muteOnFocusLoss")));
}

#[test]
fn migrate_b316_linux_stream_prefs_json() {
    let dir = TempDir::new().unwrap();
    let stream_prefs_path = dir.path().join("stream-prefs.json");
    fs::write(
        &stream_prefs_path,
        r#"{
            "width": 2560,
            "height": 1440,
            "resolutionMode": "match_host",
            "fps": 120,
            "bitrateKbps": 40000,
            "codec": "av1",
            "audioConfig": "surround51",
            "framePacing": "smoothest_video",
            "hdrEnabled": true,
            "playAudioOnHost": true,
            "optimizeGameSettings": false,
            "stretchVideo": false,
            "enablePip": true,
            "preferredDisplayId": "DP-1"
        }"#,
    )
    .unwrap();

    let ui_prefs_path = dir.path().join("ui-prefs.json");
    fs::write(&ui_prefs_path, r#"{"privacyScreen": true}"#).unwrap();

    let sources = LegacyConfigSources {
        linux_stream_prefs_json: Some(stream_prefs_path),
        ui_prefs_json: Some(ui_prefs_path),
        ..Default::default()
    };

    let (doc, report) = migrate_legacy_files(&sources).expect("linux migration must succeed");
    assert_eq!(report.migrated_sources.len(), 2);

    let defaults = &doc.client_ref().unwrap().defaults;
    let video = defaults.video.as_ref().unwrap();
    assert_eq!(video.resolution.as_deref(), Some("2560x1440"));
    assert_eq!(video.resolution_mode, Some(ResolutionMode::MatchHost));
    assert_eq!(video.fps, Some(120));
    assert_eq!(video.bitrate_kbps, Some(40_000));
    assert_eq!(video.codec, Some(VideoCodec::Av1));
    assert_eq!(video.frame_pacing, Some(FramePacing::Smoothest));
    assert_eq!(video.enable_hdr, Some(true));
    assert_eq!(video.stretch_video, Some(false));

    let audio = defaults.audio.as_ref().unwrap();
    assert_eq!(audio.channels, Some(AudioChannels::Surround51));
    assert_eq!(audio.play_audio_on_host, Some(true));

    let display = defaults.host_display_and_session.as_ref().unwrap();
    assert_eq!(display.optimize_game_settings_sops, Some(false));
    assert_eq!(display.target_display_id.as_deref(), Some("DP-1"));
    // Preserved alongside ui-prefs.json
    assert_eq!(display.privacy_screen_off, Some(true));

    let collab = defaults.collaboration_and_lifecycle.as_ref().unwrap();
    assert_eq!(collab.enable_pip, Some(true));
}

#[test]
fn migrate_b451_linux_hosts_registry_wrapper_and_per_host_stream_prefs() {
    let dir = TempDir::new().unwrap();
    let stream_prefs_path = dir.path().join("stream-prefs.json");
    fs::write(
        &stream_prefs_path,
        r#"{
            "width": 1920,
            "height": 1080,
            "fps": 60,
            "bitrateKbps": 20000
        }"#,
    )
    .unwrap();

    // Linux ComputerRegistry serializes `{ "computers": [ ... ] }`.
    let hosts_path = dir.path().join("hosts.json");
    fs::write(
        &hosts_path,
        r#"{
            "computers": [
                {
                    "uuid": "host-full-plus-override",
                    "name": "Gaming PC",
                    "localAddress": "192.168.1.50",
                    "streamPrefs": {
                        "width": 2560,
                        "height": 1440,
                        "fps": 120,
                        "bitrateKbps": 40000
                    },
                    "streamPrefsOverrides": {
                        "bitrateKbps": 12000
                    }
                },
                {
                    "uuid": "host-sparse-override",
                    "name": "Laptop",
                    "localAddress": "192.168.1.51",
                    "streamPrefsOverrides": {
                        "bitrateKbps": 8000
                    }
                }
            ]
        }"#,
    )
    .unwrap();

    let sources = LegacyConfigSources {
        linux_stream_prefs_json: Some(stream_prefs_path),
        hosts_json: Some(hosts_path),
        ..Default::default()
    };

    let (doc, _report) = migrate_legacy_files(&sources).expect("Linux wrapper migration must succeed");
    let client = doc.client_ref().unwrap();
    let host1 = client
        .hosts
        .iter()
        .find(|h| h.host_uuid == "host-full-plus-override")
        .unwrap();
    let v1 = host1.settings.video.as_ref().unwrap();
    assert_eq!(v1.resolution.as_deref(), Some("2560x1440"));
    assert_eq!(v1.fps, Some(120));
    // Sparse override takes precedence over full snapshot bitrateKbps (40000 -> 12000).
    assert_eq!(v1.bitrate_kbps, Some(12_000));

    let host2 = client
        .hosts
        .iter()
        .find(|h| h.host_uuid == "host-sparse-override")
        .unwrap();
    let v2 = host2.settings.video.as_ref().unwrap();
    // Only bitrateKbps is set; resolution/fps remain None to inherit global defaults.
    assert_eq!(v2.resolution, None);
    assert_eq!(v2.fps, None);
    assert_eq!(v2.bitrate_kbps, Some(8_000));

    // Empty Linux wrapper `{ "computers": [] }` is valid.
    let mut empty_doc = SettingsDocument::new_client_only();
    let mut empty_report = MigrationReport::default();
    migrate_legacy_hosts_json(r#"{"computers":[]}"#, &mut empty_doc, &mut empty_report)
        .expect("empty Linux registry wrapper must succeed");

    // Malformed object without `computers` array must still fail.
    let mut bad_doc = SettingsDocument::new_client_only();
    let mut bad_report = MigrationReport::default();
    assert!(migrate_legacy_hosts_json(r#"{"invalid":1}"#, &mut bad_doc, &mut bad_report).is_err());

    // B451-03: JSON Schema displayScalePercent matches Rust 0 or 50..=500.
    let schema: serde_json::Value = serde_json::from_str(SCHEMA_V2_JSON).unwrap();
    let scale_schema = &schema["$defs"]["HostStreamProfile"]["properties"]["hostDisplayAndSession"]
        ["properties"]["displayScalePercent"];
    let one_of = scale_schema["oneOf"].as_array().expect("displayScalePercent must use oneOf");
    assert_eq!(one_of[0]["const"], 0);
    assert_eq!(one_of[1]["minimum"], 50);
    assert_eq!(one_of[1]["maximum"], 500);
}

#[test]
fn store_b316_unsupported_schema_backup_error_and_transactional_save_cas() {
    let dir = TempDir::new().unwrap();
    let primary = dir.path().join("settings.json");
    let store = SettingsStore::at_path(PrivilegeScope::UserClient, primary.clone());

    // Create valid rev 1 and rev 2 so `.bak` holds valid rev 1.
    let mut doc = SettingsDocument::new_client_only();
    store.save_cas(&mut doc, 0).unwrap();
    store.save_cas(&mut doc, 1).unwrap();
    assert!(store.paths().backup.exists());

    // Overwrite primary with a future v3 schema containing unknown fields.
    fs::write(
        &primary,
        br#"{"schemaVersion": 3, "revision": 10, "futureFeature": true}"#,
    )
    .unwrap();

    // Load MUST return UnsupportedSchemaVersion, NOT silently fall back to `.bak`.
    let load_err = store.load_with_status().unwrap_err();
    assert!(matches!(
        load_err,
        SettingsError::UnsupportedSchemaVersion {
            found: 3,
            expected: 2
        }
    ));

    // save_cas MUST also refuse to overwrite v3 as rev 0, AND must not pollute `doc.revision` / `doc.updated_at`.
    let orig_rev = doc.revision;
    let orig_updated_at = doc.updated_at.clone();
    let save_err = store.save_cas(&mut doc, 0).unwrap_err();
    assert!(matches!(
        save_err,
        SettingsError::UnsupportedSchemaVersion {
            found: 3,
            expected: 2
        }
    ));
    assert_eq!(doc.revision, orig_rev);
    assert_eq!(doc.updated_at, orig_updated_at);

    // Primary missing + corrupt `.bak` MUST return an error, NOT `InitializedDefault`.
    fs::remove_file(&primary).unwrap();
    fs::write(&store.paths().backup, b"{corrupt backup json").unwrap();
    assert!(store.load_with_status().is_err());

    // Failure during atomic replace (primary path is a directory) MUST NOT mutate caller's doc.
    let dir_target = dir.path().join("as_dir_settings.json");
    fs::create_dir(&dir_target).unwrap();
    let bad_store = SettingsStore::at_path(PrivilegeScope::UserClient, dir_target);
    let mut clean_doc = SettingsDocument::new_client_only();
    assert_eq!(clean_doc.revision, 0);
    assert!(clean_doc.updated_at.is_none());
    assert!(bad_store.save_cas(&mut clean_doc, 0).is_err());
    assert_eq!(clean_doc.revision, 0);
    assert!(clean_doc.updated_at.is_none());
}

#[test]
fn b321_schema_contract_validation_patch_rollback_and_merge_semantics() {
    // 1. JSON Schema contract checks
    let schema: serde_json::Value = serde_json::from_str(SCHEMA_V2_JSON).unwrap();
    assert_eq!(schema["properties"]["revision"]["maximum"], u64::MAX);
    assert!(schema["$defs"]["ClientNamespace"].get("required").is_none());
    assert_eq!(
        schema["$defs"]["ControlledHostEntry"]["required"],
        json!(["hostUuid", "name"])
    );
    assert_eq!(
        schema["$defs"]["ControlledHostEntry"]["properties"]["hostUuid"]["minLength"],
        1
    );
    let wan_props = &schema["$defs"]["HostStreamProfile"]["properties"]["video"]["properties"]
        ["wanOverride"]["properties"];
    assert_eq!(wan_props["fps"]["minimum"], 10);
    assert_eq!(wan_props["fps"]["maximum"], 480);
    assert_eq!(wan_props["bitrateKbps"]["minimum"], 500);
    assert_eq!(wan_props["bitrateKbps"]["maximum"], 500000);
    assert_eq!(
        schema["$defs"]["ClientPresetPools"]["properties"]["keyMappings"]["items"]["type"],
        "object"
    );

    // 2. Profile & Host display validation bounds
    let bad_res = HostStreamProfile {
        video: Some(VideoProfile {
            resolution: Some("not-a-res".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(bad_res.validate().is_err());

    let bad_custom_res = HostStreamProfile {
        video: Some(VideoProfile {
            custom_resolutions: Some(vec!["1920x1080".into(), "100x100".into()]),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(bad_custom_res.validate().is_err());

    let bad_vrr_zero = HostStreamProfile {
        host_display_and_session: Some(HostDisplayAndSessionProfile {
            virtual_refresh_rate: Some(0),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(bad_vrr_zero.validate().is_err());

    let bad_scale = HostStreamProfile {
        host_display_and_session: Some(HostDisplayAndSessionProfile {
            display_scale_percent: Some(49),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(bad_scale.validate().is_err());

    let ok_scale_zero_and_clear = HostStreamProfile {
        host_display_and_session: Some(HostDisplayAndSessionProfile {
            virtual_resolution: Some(String::new()),
            virtual_refresh_rate: Some(120),
            display_scale_percent: Some(0),
            ..Default::default()
        }),
        ..Default::default()
    };
    assert!(ok_scale_zero_and_clear.validate().is_ok());

    let mut bad_host_doc = SettingsDocument::new_host_only();
    bad_host_doc
        .host
        .as_mut()
        .unwrap()
        .client_policies
        .push(ClientPolicyEntry {
            client_uuid: "c1".into(),
            cert_fingerprint: "fp".into(),
            name: "Tab".into(),
            trusted: true,
            last_connected: None,
            permissions: ClientPermissions::default(),
            remembered_virtual_display: RememberedVirtualDisplay {
                width: 1920,
                height: 1080,
                fps: 0,
                scale_percent: 100,
                prefer_super_screen: false,
            },
        });
    assert!(bad_host_doc.validate().is_err());

    // 3. Presets must be JSON objects
    let mut bad_preset_doc = SettingsDocument::new_client_only();
    bad_preset_doc
        .client
        .as_mut()
        .unwrap()
        .presets
        .key_mappings
        .push(json!("not-an-object"));
    assert!(bad_preset_doc.validate().is_err());

    // 4. patch_host_settings rolls back cleanly on validation failure
    let mut doc = SettingsDocument::new_client_only();
    let client = doc.client.as_mut().unwrap();
    let mut h = ControlledHostEntry::new("h-atomic", "Atomic PC");
    h.settings.video = Some(VideoProfile {
        fps: Some(60),
        ..Default::default()
    });
    client.hosts.push(h);

    let err = client
        .patch_host_settings("h-atomic", |s| {
            s.video.get_or_insert_with(Default::default).fps = Some(9999);
        })
        .unwrap_err();
    assert!(matches!(err, SettingsError::Validation(_)));
    assert_eq!(
        client
            .find_host("h-atomic")
            .unwrap()
            .settings
            .video
            .as_ref()
            .unwrap()
            .fps,
        Some(60)
    );

    // 5. Merge: WAN override with fixed resolution forces ResolutionMode::Fixed,
    //    and Some("") clears inherited optional strings back to None.
    let defaults = HostStreamProfile {
        video: Some(VideoProfile {
            resolution_mode: Some(ResolutionMode::MatchClient),
            wan_override: Some(WanOverride {
                enabled: Some(true),
                resolution: Some("1280x720".into()),
                fps: Some(30),
                bitrate_kbps: Some(6_000),
            }),
            ..Default::default()
        }),
        host_display_and_session: Some(HostDisplayAndSessionProfile {
            target_display_id: Some("\\\\.\\DISPLAY1".into()),
            virtual_resolution: Some("2560x1440".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let host_override = HostStreamProfile {
        host_display_and_session: Some(HostDisplayAndSessionProfile {
            target_display_id: Some(String::new()),
            virtual_resolution: Some(String::new()),
            ..Default::default()
        }),
        ..Default::default()
    };

    let eff_lan = resolve_effective_profile(&defaults, &host_override, NetworkRouteKind::Lan);
    assert_eq!(eff_lan.video.resolution_mode, ResolutionMode::MatchClient);
    assert_eq!(eff_lan.host_display_and_session.target_display_id, None);
    assert_eq!(eff_lan.host_display_and_session.virtual_resolution, None);

    let eff_wan = resolve_effective_profile(&defaults, &host_override, NetworkRouteKind::Wan);
    assert_eq!(eff_wan.video.resolution, "1280x720");
    assert_eq!(eff_wan.video.resolution_mode, ResolutionMode::Fixed);
}

#[test]
fn corrupt_primary_without_bak_is_archived_before_overwrite_and_migration_edge_cases() {
    let dir = TempDir::new().unwrap();
    let primary = dir.path().join("settings.json");
    let corrupt_payload = b"{ corrupt json from power loss";
    fs::write(&primary, corrupt_payload).unwrap();

    let store = SettingsStore::at_path(PrivilegeScope::UserClient, primary.clone());
    let mut fresh = SettingsDocument::new_client_only();
    let rev = store.save_cas(&mut fresh, 0).unwrap();
    assert_eq!(rev, 1);

    let archived_corrupt: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .filter_map(std::result::Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains("settings.json.corrupt."))
        .collect();
    assert_eq!(archived_corrupt.len(), 1);
    assert_eq!(fs::read(archived_corrupt[0].path()).unwrap(), corrupt_payload);

    // P2-125: archive_migrated_file preserves existing .migrated.v1
    let legacy = dir.path().join("hosts.json");
    fs::write(&legacy, b"[1]").unwrap();
    let first = archive_migrated_file(&legacy).unwrap();
    assert!(first.ends_with("hosts.json.migrated.v1"));
    fs::write(&legacy, b"[2]").unwrap();
    let second = archive_migrated_file(&legacy).unwrap();
    assert_ne!(first, second);
    assert_eq!(fs::read(&first).unwrap(), b"[1]");
    assert_eq!(fs::read(&second).unwrap(), b"[2]");

    // P2-153 & P2-154: unknown theme warning + clamping out-of-range fps/bitrate
    let mut doc = SettingsDocument::new_client_only();
    let mut report = MigrationReport::default();
    migrate_legacy_ui_prefs_json(r#"{"theme":"sepia"}"#, &mut doc, &mut report).unwrap();
    assert!(report.warnings.iter().any(|w| w.contains("sepia")));
    migrate_legacy_default_stream_settings_json(
        r#"{"framesPerSecond":1000,"bitrateKbps":10}"#,
        &mut doc,
        &mut report,
    )
    .unwrap();
    let video = doc.client_ref().unwrap().defaults.video.as_ref().unwrap();
    assert_eq!(video.fps, Some(480));
    assert_eq!(video.bitrate_kbps, Some(500));
    assert!(report.warnings.iter().any(|w| w.contains("framesPerSecond")));
    assert!(report.warnings.iter().any(|w| w.contains("bitrateKbps")));
}

#[test]
fn host_and_client_service_defaults_match_schema_json() {
    let host_svc = HostServiceSettings::default();
    let client_global = ClientGlobalSettings::default();
    let schema: serde_json::Value = serde_json::from_str(SCHEMA_V2_JSON).unwrap();
    let svc_props = &schema["$defs"]["HostNamespace"]["properties"]["global"]["properties"]
        ["service"]["properties"];
    let client_props = &schema["$defs"]["ClientGlobalSettings"]["properties"];

    // silentStart unified to true across Host, Client, and JSON Schema
    assert!(host_svc.silent_start);
    assert!(client_global.tray_silent_start);
    assert_eq!(svc_props["silentStart"]["default"], json!(true));
    assert_eq!(client_props["traySilentStart"]["default"], json!(true));

    // language unified to "system" across Host, Client, and JSON Schema
    assert_eq!(host_svc.language, "system");
    assert_eq!(client_global.language, "system");
    assert_eq!(svc_props["language"]["default"], json!("system"));
    assert_eq!(client_props["language"]["default"], json!("system"));

    // autoUnlockEnabled defaults off (opt-in) across Host and JSON Schema
    assert!(!host_svc.auto_unlock_enabled);
    assert_eq!(svc_props["autoUnlockEnabled"]["default"], json!(false));

    // Deserializing empty JSON object produces identical defaults
    let deserialized_svc: HostServiceSettings = serde_json::from_str("{}").unwrap();
    assert_eq!(deserialized_svc, host_svc);
}


