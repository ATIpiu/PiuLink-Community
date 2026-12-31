use super::*;
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "piulink-vdev-{tag}-{}",
        Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn classifies_virtual_display_mic_and_speaker_names() {
    assert_eq!(classify_device_name("MttVDD Virtual Display"), Some("vdd"));
    assert_eq!(classify_device_name("PiuLink Virtual Display"), Some("vdd"));
    assert_eq!(classify_device_name("Virtual Display Driver"), Some("vdd"));
    assert_eq!(classify_device_name("IddSampleDriver"), Some("vdd"));
    assert_eq!(
        classify_device_name("GameViewer Virtual Display Adapter"),
        None
    );
    assert_eq!(classify_device_name("Parsec Virtual Display"), None);
    assert_eq!(classify_device_name("PiuLinkMic Virtual Audio"), Some("mic"));
    assert_eq!(classify_device_name("CABLE Output (VB-Audio)"), Some("mic"));
    assert_eq!(
        classify_device_name("Steam Streaming Speakers"),
        Some("speaker")
    );
    assert_eq!(classify_device_name("NVIDIA GeForce RTX 5090 D"), None);
}

#[test]
fn msi_and_setup_audio_actions_persist_state() {
    let dir = temp_dir("msi");
    let pkg_dir = dir.join("drivers");
    fs::create_dir_all(&pkg_dir).unwrap();
    fs::write(pkg_dir.join("PiuLinkMic.inf"), b"; test inf").unwrap();

    let mgr = VirtualDeviceManager::new(dir.join("vdev.json"), vec![pkg_dir]);
    assert!(mgr.has_mic_package());
    assert!(!mgr.has_display_package());

    let s1 = mgr.dispatch_flag("--msi-install-display").unwrap();
    assert_eq!(s1.display_phase.as_deref(), Some("installed"));

    let s2 = mgr.dispatch_flag("--msi-rollback-display").unwrap();
    assert_eq!(s2.display_phase.as_deref(), Some("rolled-back"));

    let s3 = mgr.dispatch_flag("--msi-commit-display").unwrap();
    assert_eq!(s3.display_phase.as_deref(), Some("committed"));

    let s4 = mgr.dispatch_flag("--msi-install-microphone").unwrap();
    assert_eq!(s4.microphone_phase.as_deref(), Some("installed"));

    let s5 = mgr.dispatch_flag("--msi-rollback-microphone").unwrap();
    assert_eq!(s5.microphone_phase.as_deref(), Some("rolled-back"));

    let s6 = mgr.dispatch_flag("--msi-commit-microphone").unwrap();
    assert_eq!(s6.microphone_phase.as_deref(), Some("committed"));

    let s7 = mgr.dispatch_flag("--save-setup-audio").unwrap();
    assert!(!s7.saved_audio_snapshot.as_ref().unwrap().restored);

    let s8 = mgr.dispatch_flag("--restore-setup-audio").unwrap();
    assert!(s8.saved_audio_snapshot.as_ref().unwrap().restored);

    assert!(mgr.dispatch_flag("--unknown-flag").is_err());

    let status = mgr.probe();
    assert!(status.mic_has_package);
    assert!(!status.vdd_status.is_empty());

    let display_dir = dir.join("drivers").join("display");
    fs::create_dir_all(&display_dir).unwrap();
    fs::write(display_dir.join("MttVDD.inf"), b"; test inf").unwrap();
    let mgr_with_display =
        VirtualDeviceManager::new(dir.join("vdev.json"), vec![dir.join("drivers")]);
    assert!(mgr_with_display.has_display_package());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn vdd_instance_id_allowlist_and_xml_helpers_work() {
    assert!(is_allowed_vdd_instance_id(r"ROOT\DISPLAY\0000"));
    assert!(is_allowed_vdd_instance_id(r"root\display\PIULINK_VDD.1"));
    assert!(!is_allowed_vdd_instance_id(r"PCI\VEN_10DE\0000"));
    assert!(!is_allowed_vdd_instance_id(r"ROOT\DISPLAY\0000; calc.exe"));
    assert!(!is_allowed_vdd_instance_id(r"ROOT\DISPLAY\"));

    let sample_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<vdd_settings>
  <monitors>
<count>1</count>
  </monitors>
  <global>
<g_refresh_rate>60</g_refresh_rate>
  </global>
  <resolutions>
<resolution>
  <width>1920</width>
  <height>1080</height>
  <refresh_rate>60</refresh_rate>
</resolution>
  </resolutions>
</vdd_settings>"#;
    assert_eq!(parse_vdd_monitor_count(sample_xml), Some(1));
    assert_eq!(parse_vdd_monitor_count("<vdd_settings/>"), None);

    let dir = temp_dir("vdd-xml");
    let xml_path = dir.join("vdd_settings.xml");
    fs::write(&xml_path, sample_xml).unwrap();

    // Adding an already-present resolution + rate is a no-op.
    assert!(!ensure_vdd_resolution_in_xml(&xml_path, 1920, 1080, Some(60)).unwrap());

    // Adding a custom resolution + rate updates XML.
    assert!(ensure_vdd_resolution_in_xml(&xml_path, 2560, 1600, Some(120)).unwrap());
    let updated = fs::read_to_string(&xml_path).unwrap();
    assert!(updated.contains("<width>2560</width>"));
    assert!(updated.contains("<height>1600</height>"));
    assert!(updated.contains("<g_refresh_rate>120</g_refresh_rate>"));

    // Second call for same custom resolution is a no-op.
    assert!(!ensure_vdd_resolution_in_xml(&xml_path, 2560, 1600, Some(120)).unwrap());

    // CustomEdid=true must not be modified.
    let custom_edid_xml = "<vdd_settings><options><CustomEdid>true</CustomEdid></options><resolutions></resolutions></vdd_settings>";
    fs::write(&xml_path, custom_edid_xml).unwrap();
    assert!(!ensure_vdd_resolution_in_xml(&xml_path, 3840, 2160, Some(144)).unwrap());

    // Limit > 16 must fail immediately.
    assert!(set_vdd_monitor_count(17).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn stale_package_directory_uses_existing_driver_settings_only() {
    let root = temp_dir("stale-vdd-path");
    let configured = root.join("removed-package");
    let fallback = root.join("driver");
    use super::vdd_settings::settings_location;
    assert_eq!(settings_location(&configured, &fallback), configured);
    fs::create_dir(&fallback).unwrap();
    fs::write(fallback.join("vdd_settings.xml"), "<vdd_settings/>").unwrap();
    assert_eq!(settings_location(&configured, &fallback), fallback);
    fs::create_dir(&configured).unwrap();
    assert_eq!(settings_location(&configured, &fallback), configured);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn provision_vdd_settings_copies_and_upgrades_from_driver_dir() {
    let dir = temp_dir("vdd-provision");
    let driver_dir = dir.join("drivers").join("display");
    let target_dir = dir.join("vdd_target");
    fs::create_dir_all(&driver_dir).unwrap();
    let inf = driver_dir.join("MttVDD.inf");
    fs::write(&inf, "; inf").unwrap();
    fs::write(
        driver_dir.join("vdd_settings.xml"),
        "<vdd_settings><monitors><count>1</count></monitors><global></global><resolutions></resolutions></vdd_settings>",
    )
    .unwrap();

    assert!(provision_vdd_settings_from_dir(&inf, &target_dir).unwrap());
    let provisioned = fs::read_to_string(target_dir.join("vdd_settings.xml")).unwrap();
    assert!(provisioned.contains("<width>1920</width>"));
    assert!(provisioned.contains("<width>2560</width>"));
    assert!(provisioned.split("</resolution>").any(|block| {
        block.contains("<width>1440</width>") && block.contains("<height>2160</height>")
    }));
    assert!(!provision_vdd_settings_from_dir(&inf, &target_dir).unwrap());
    assert!(provisioned.contains("<g_refresh_rate>120</g_refresh_rate>"));

    #[cfg(all(windows, target_arch = "x86_64"))]
    {
        use std::mem::size_of;
        assert_eq!(size_of::<vdd_setup::SpDevinfoData>(), 32);
        assert_eq!(size_of::<vdd_setup::SpDevinstallParamsW>(), 584);
        assert_eq!(size_of::<vdd_setup::SpDrvinfoDataW>(), 1568);
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn provision_vdd_settings_prunes_bloated_resolution_table_to_safe_cap() {
    let dir = temp_dir("vdd-prune-bloat");
    let driver_dir = dir.join("drivers").join("display");
    let target_dir = dir.join("vdd_target");
    fs::create_dir_all(&driver_dir).unwrap();
    fs::create_dir_all(&target_dir).unwrap();
    let inf = driver_dir.join("MttVDD.inf");
    fs::write(&inf, "; inf").unwrap();

    let mut resolutions = String::new();
    for i in 0..27 {
        let w = 1000 + i * 16;
        let h = 600 + i * 10;
        resolutions.push_str(&format!(
            "  <resolution><!-- piulink-dynamic-custom --><width>{w}</width><height>{h}</height><refresh_rate>60</refresh_rate></resolution>\n"
        ));
    }
    let bloated = format!(
        "<vdd_settings><monitors><count>1</count></monitors><global></global><resolutions>\n{resolutions}</resolutions></vdd_settings>"
    );
    fs::write(target_dir.join("vdd_settings.xml"), bloated).unwrap();

    assert!(provision_vdd_settings_from_dir(&inf, &target_dir).unwrap());
    let pruned = fs::read_to_string(target_dir.join("vdd_settings.xml")).unwrap();
    let count = pruned.matches("<resolution>").count();
    assert!(count <= 12, "expected <= 12 resolutions after pruning, got {count}");
    assert!(pruned.contains("<g_refresh_rate>120</g_refresh_rate>"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn vdd_1167_recovery_trigger_only_on_enable_1167() {
    assert!(vdd::should_attempt_1167_recovery(true, Some(1167)));
    assert!(!vdd::should_attempt_1167_recovery(false, Some(1167)));
    assert!(!vdd::should_attempt_1167_recovery(true, Some(5)));
    assert!(!vdd::should_attempt_1167_recovery(true, Some(1)));
    assert!(!vdd::should_attempt_1167_recovery(true, Some(3010)));
    assert!(!vdd::should_attempt_1167_recovery(true, None));

    assert!(vdd::is_remove_device_ignorable_exit(Some(0)));
    assert!(vdd::is_remove_device_ignorable_exit(Some(3010)));
    assert!(vdd::is_remove_device_ignorable_exit(Some(259)));
    assert!(vdd::is_remove_device_ignorable_exit(Some(1168)));
    assert!(!vdd::is_remove_device_ignorable_exit(Some(5)));
    assert!(!vdd::is_remove_device_ignorable_exit(Some(1)));
    assert!(!vdd::is_remove_device_ignorable_exit(None));
}

#[test]
fn vdd_1167_recovery_orchestration_removes_reinstalls_and_retries_enable() {
    let steps = RefCell::new(Vec::new());
    let recovered = vdd::recover_vdd_1167_with_ops(
        r"ROOT\DISPLAY\0000",
        |inst| {
            steps.borrow_mut().push(format!("remove:{inst}"));
            Ok(())
        },
        || {
            steps.borrow_mut().push("reinstall_and_scan".to_string());
            Ok(())
        },
        || {
            steps.borrow_mut().push("resolve".to_string());
            Some(r"ROOT\DISPLAY\PIULINK".to_string())
        },
        |target| {
            steps.borrow_mut().push(format!("enable:{target}"));
            Ok(())
        },
    )
    .unwrap();

    assert_eq!(recovered, r"ROOT\DISPLAY\PIULINK");
    assert_eq!(
        *steps.borrow(),
        vec![
            r"remove:ROOT\DISPLAY\0000",
            "reinstall_and_scan",
            "resolve",
            r"enable:ROOT\DISPLAY\PIULINK",
        ]
    );

    // Fatal remove failure aborts before reinstall or enable retry.
    let aborted_steps = RefCell::new(Vec::new());
    let err = vdd::recover_vdd_1167_with_ops(
        r"ROOT\DISPLAY\0000",
        |_| anyhow::bail!("access denied"),
        || {
            aborted_steps.borrow_mut().push("reinstall");
            Ok(())
        },
        || Some(r"ROOT\DISPLAY\PIULINK".to_string()),
        |_| {
            aborted_steps.borrow_mut().push("enable");
            Ok(())
        },
    )
    .unwrap_err();
    assert!(err.to_string().contains("access denied"));
    assert!(aborted_steps.borrow().is_empty());

    // Missing device after reinstall/scan fails without calling enable.
    let mut enable_called = false;
    let err = vdd::recover_vdd_1167_with_ops(
        r"ROOT\DISPLAY\0000",
        |_| Ok(()),
        || Ok(()),
        || None,
        |_| {
            enable_called = true;
            Ok(())
        },
    )
    .unwrap_err();
    assert!(!enable_called);
    assert!(err.to_string().contains("no MttVDD device appeared"));

    // Disallowed instance ID is rejected before calling enable.
    let mut disallowed_enable = false;
    let err = vdd::recover_vdd_1167_with_ops(
        r"ROOT\DISPLAY\0000",
        |_| Ok(()),
        || Ok(()),
        || Some(r"PCI\VEN_10DE\0000".to_string()),
        |_| {
            disallowed_enable = true;
            Ok(())
        },
    )
    .unwrap_err();
    assert!(!disallowed_enable);
    assert!(err.to_string().contains("safety allow-list"));
}

#[test]
fn find_driver_store_vdd_inf_selects_matching_arch() {
    let dir = temp_dir("vdd-driverstore");
    let amd64_dir = dir.join("mttvdd.inf_amd64_deadbeef");
    let arm64_dir = dir.join("mttvdd.inf_arm64_cafebabe");
    fs::create_dir_all(&amd64_dir).unwrap();
    fs::create_dir_all(&arm64_dir).unwrap();
    let amd64_inf = amd64_dir.join("MttVDD.inf");
    let arm64_inf = arm64_dir.join("MttVDD.inf");
    fs::write(&amd64_inf, "; amd64").unwrap();
    fs::write(&arm64_inf, "; arm64").unwrap();

    assert_eq!(
        vdd::find_driver_store_vdd_inf_in(&dir, false).as_deref(),
        Some(amd64_inf.as_path())
    );
    assert_eq!(
        vdd::find_driver_store_vdd_inf_in(&dir, true).as_deref(),
        Some(arm64_inf.as_path())
    );

    // Cross-arch fallback must be rejected when only the opposite architecture exists.
    let _ = fs::remove_dir_all(&amd64_dir);
    assert_eq!(vdd::find_driver_store_vdd_inf_in(&dir, false), None);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn build_1167_recovery_ps_script_handles_devcon_pnputil_and_scan() {
    let pnputil = Path::new(r"C:\Windows\System32\pnputil.exe");
    let inf = Path::new(r"C:\Drivers\MttVDD.inf");
    let devcon = Path::new(r"C:\Drivers\devcon.exe");

    let without_inf = vdd::build_1167_recovery_ps_script(pnputil, r"ROOT\DISPLAY\0000", None, None);
    assert!(!without_inf.contains("/remove-device"));
    assert!(without_inf.contains("No compatible MttVDD driver INF"));

    let with_devcon =
        vdd::build_1167_recovery_ps_script(pnputil, r"ROOT\DISPLAY\0000", Some(inf), Some(devcon));
    assert!(with_devcon.contains(r"/remove-device 'ROOT\DISPLAY\0000'"));
    assert!(with_devcon.contains(r"& 'C:\Drivers\devcon.exe' install 'C:\Drivers\MttVDD.inf' 'Root\MttVDD'"));
    assert!(with_devcon.contains(r"/scan-devices"));
    assert!(with_devcon.contains(r"if (-not $targetId) { exit 1167 }"));
    assert!(with_devcon.contains(r"/enable-device $targetId"));

    let with_pnputil_only =
        vdd::build_1167_recovery_ps_script(pnputil, r"ROOT\DISPLAY\0000", Some(inf), None);
    assert!(with_pnputil_only.contains(r"/remove-device 'ROOT\DISPLAY\0000'"));
    assert!(with_pnputil_only.contains(r"/add-driver 'C:\Drivers\MttVDD.inf' /install"));
    assert!(with_pnputil_only.contains(r"/scan-devices"));
    assert!(with_pnputil_only.contains(r"/enable-device $targetId"));
}

#[test]
fn matches_vdd_adapter_handles_hw_variants_and_friendly_names() {
    assert!(vdd::matches_vdd_adapter(Some(r"ROOT\MttVDD"), ""));
    assert!(vdd::matches_vdd_adapter(Some(r"ROOT\VirtualDisplayDriver"), ""));
    assert!(vdd::matches_vdd_adapter(None, "PiuLink Virtual Display"));
    assert!(vdd::matches_vdd_adapter(Some(r"ROOT\DISPLAY\0001"), "Virtual Display Driver"));
    assert!(vdd::matches_vdd_adapter(Some(r"ROOT\DISPLAY\0002"), "MikeTheTech Virtual Monitor"));
    assert!(vdd::matches_vdd_adapter(Some(r"ROOT\MTTVDD\0000"), "VDD by MTT"));
    assert!(vdd::matches_vdd_adapter(None, "IddSampleDriver"));
    assert!(!vdd::matches_vdd_adapter(Some(r"PCI\VEN_10DE"), "NVIDIA GeForce RTX 4090"));
    assert!(!vdd::matches_vdd_adapter(None, "Generic PnP Monitor"));
}

#[test]
fn select_best_vdd_candidate_preserves_phantom_installed_adapter() {
    let phantom = vdd::VddDeviceInfo {
        installed: true,
        enabled: false,
        state_known: false,
        instance_id: Some(r"ROOT\DISPLAY\0000".to_string()),
        display_name: "Virtual Display Driver".to_string(),
        problem_code: None,
    };
    let chosen = vdd::select_best_vdd_candidate(vec![phantom.clone()]);
    assert!(chosen.installed);
    assert_eq!(chosen.instance_id.as_deref(), Some(r"ROOT\DISPLAY\0000"));
    assert!(!chosen.enabled);

    let enabled = vdd::VddDeviceInfo {
        installed: true,
        enabled: true,
        state_known: true,
        instance_id: Some(r"ROOT\DISPLAY\PIULINK".to_string()),
        display_name: "PiuLink Virtual Display".to_string(),
        problem_code: None,
    };
    let chosen2 = vdd::select_best_vdd_candidate(vec![phantom, enabled]);
    assert!(chosen2.installed && chosen2.enabled);
    assert_eq!(chosen2.instance_id.as_deref(), Some(r"ROOT\DISPLAY\PIULINK"));
}

#[test]
fn vdd_instance_id_allowlist_accepts_display_and_mttvdd_roots() {
    assert!(vdd::is_allowed_vdd_instance_id(r"ROOT\DISPLAY\0000"));
    assert!(vdd::is_allowed_vdd_instance_id(r"ROOT\DISPLAY\PIULINK"));
    assert!(vdd::is_allowed_vdd_instance_id(r"ROOT\MTTVDD\0000"));
    assert!(!vdd::is_allowed_vdd_instance_id(r"PCI\VEN_10DE\0000"));
    assert!(!vdd::is_allowed_vdd_instance_id(r"ROOT\DISPLAY\bad;cmd"));
}

#[test]
fn vdd_release_download_urls_pin_official_release_and_reject_mirrors() {
    let x64_urls = vdd::vdd_release_download_urls(false);
    assert_eq!(x64_urls.len(), 3);
    assert_eq!(
        x64_urls[0],
        "https://piulink.atipiu.org:8443/releases/drivers/vdd/25.7.23/VirtualDisplayDriver-x86.Driver.Only.zip"
    );
    assert!(x64_urls[1].contains("releases/download/25.7.23/VirtualDisplayDriver-x86.Driver.Only.zip"));
    assert!(x64_urls[2].starts_with("https://piulink.atipiu.org/releases/drivers/vdd/25.7.23/"));
    assert!(x64_urls.iter().all(|u| vdd::is_allowed_vdd_download_url(u)));
    assert!(!x64_urls.iter().any(|u| u.contains("gh-proxy.com") || u.contains("ghfast.top")));
    assert!(!vdd::is_allowed_vdd_download_url("https://gh-proxy.com/https://github.com/a/b.zip"));
    assert!(!vdd::is_allowed_vdd_download_url("http://github.com/VirtualDrivers/a.zip"));

    let arm64_urls = vdd::vdd_release_download_urls(true);
    assert_eq!(arm64_urls.len(), 3);
    assert_eq!(
        arm64_urls[0],
        "https://piulink.atipiu.org:8443/releases/drivers/vdd/25.7.23/VirtualDisplayDriver-ARM64.Driver.Only.zip"
    );
    assert!(arm64_urls[1].contains("releases/download/25.7.23/VirtualDisplayDriver-ARM64.Driver.Only.zip"));
    assert!(arm64_urls[2].starts_with("https://piulink.atipiu.org/releases/drivers/vdd/25.7.23/"));
    assert!(arm64_urls.iter().all(|u| vdd::is_allowed_vdd_download_url(u)));

    assert!(vdd::is_rejected_archive_content_type("text/html; charset=utf-8"));
    assert!(vdd::is_rejected_archive_content_type("application/json"));
    assert!(!vdd::is_rejected_archive_content_type("application/zip"));
    assert!(!vdd::is_rejected_archive_content_type("application/octet-stream"));
}

#[test]
fn download_vdd_archive_rejects_html_spa_content_type_and_non_zip_magic() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let dir = temp_dir("vdd-dl-spa-reject");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let srv = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = sock.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            if first_line.contains("/spa") {
                let body = "<!doctype html><html><body>SPA</body></html>";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            } else {
                let body = "not-a-zip-binary";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
            let _ = sock.flush();
        }
    });

    let dest = dir.join("vdd.zip");
    let allow_local = |u: &str| u.starts_with(&format!("http://{addr}/"));

    let spa_err = vdd::download_vdd_archive_to_file_checked(
        &format!("http://{addr}/spa"),
        &dest,
        allow_local,
    )
    .unwrap_err()
    .to_string();
    assert!(spa_err.contains("Content-Type"), "got: {spa_err}");

    let magic_err = vdd::download_vdd_archive_to_file_checked(
        &format!("http://{addr}/badmagic"),
        &dest,
        allow_local,
    )
    .unwrap_err()
    .to_string();
    assert!(magic_err.contains("ZIP"), "got: {magic_err}");
    assert!(!dest.exists(), "invalid download must be removed");

    srv.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn download_vdd_archive_to_file_handles_success_redirect_and_http_error() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let dir = temp_dir("vdd-dl-http");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let payload = b"PK\x03\x04mock-vdd-zip-payload".to_vec();
    let payload_srv = payload.clone();

    let srv = std::thread::spawn(move || {
        for _ in 0..3 {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = sock.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            if first_line.contains("/redirect") {
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{addr}/ok\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = sock.write_all(resp.as_bytes());
            } else if first_line.contains("/ok") {
                assert!(req.to_ascii_lowercase().contains("user-agent: piulink-host/"));
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload_srv.len()
                );
                let _ = sock.write_all(resp.as_bytes());
                let _ = sock.write_all(&payload_srv);
            } else {
                let body = "not found";
                let resp = format!(
                    "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
            }
            let _ = sock.flush();
        }
    });

    let dest = dir.join("vdd.zip");
    let allow_local = |u: &str| u.starts_with(&format!("http://{addr}/"));
    let written = vdd::download_vdd_archive_to_file_checked(
        &format!("http://{addr}/redirect"),
        &dest,
        allow_local,
    )
    .unwrap();
    assert_eq!(written as usize, payload.len());
    assert_eq!(fs::read(&dest).unwrap(), payload);

    let err = vdd::download_vdd_archive_to_file_checked(
        &format!("http://{addr}/missing"),
        &dest,
        allow_local,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("404"), "expected HTTP 404 detail, got: {err}");

    let rejected = vdd::download_vdd_archive_to_file("http://evil.example/vdd.zip", &dest)
        .unwrap_err()
        .to_string();
    assert!(rejected.contains("拒绝非官方允许"));

    srv.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn vdd_missing_inf_error_gives_clear_chinese_guidance_when_winget_missing() {
    let msg = vdd::format_vdd_install_missing_inf_error(true, "", " (no winget)", " (net err)");
    assert!(msg.contains("未安装 WinGet"));
    assert!(msg.contains("官方驱动页"));
    assert!(!msg.contains("program not found"));
}

#[test]
fn find_vdd_assets_in_dir_locates_nested_inf_and_settings() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-vdd-assets-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let nested = dir.join("SignedDrivers").join("x64").join("VDD");
    std::fs::create_dir_all(&nested).unwrap();
    let inf_path = nested.join("MttVDD.inf");
    let xml_path = dir.join("vdd_settings.xml");
    std::fs::write(&inf_path, b"[Version]\n").unwrap();
    std::fs::write(&xml_path, b"<vdd_settings/>\n").unwrap();

    let (inf, devcon, settings) = vdd::find_vdd_assets_in_dir(&dir, false);
    assert_eq!(inf, Some(inf_path));
    assert_eq!(devcon, None);
    assert_eq!(settings, Some(xml_path));

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn setup_api_error_explains_untrusted_authenticode_publisher() {
    let err = std::io::Error::from_raw_os_error(-536870334);
    let msg = vdd_setup::format_setup_api_error("SetupCopyOEMInfW", &err);
    assert!(msg.contains("0xE0000242"));
    assert!(msg.contains("ERROR_AUTHENTICODE_PUBLISHER_NOT_TRUSTED"));
    assert!(msg.contains("SetupCopyOEMInfW failed:"));
    assert!(vdd_setup::format_setup_api_code(Some(5)).is_none());
}

#[test]
fn refresh_and_verify_vdd_mode_distinguishes_verified_vs_xml_only_vs_skipped() {
    // No active monitor in XML -> SkippedNoActiveMonitor without sending pipe command.
    let mut sent = Vec::new();
    let skipped = refresh_and_verify_vdd_mode_with(
        1720,
        1080,
        Some(120),
        || Some(0),
        |c| {
            sent.push(c);
            Ok(())
        },
        |_, _, _| true,
        3,
        std::time::Duration::ZERO,
    )
    .unwrap();
    assert_eq!(skipped, VddModeRefreshStatus::SkippedNoActiveMonitor);
    assert!(!skipped.is_verified());
    assert_eq!(skipped.as_str(), "skipped_no_active_monitor");
    assert!(sent.is_empty());

    // Mode appears on 2nd poll -> VerifiedInModeTable (with fps threaded through).
    let mut polls = 0usize;
    let verified = refresh_and_verify_vdd_mode_with(
        1721,
        1081,
        Some(120),
        || Some(1),
        |c| {
            sent.push(c);
            Ok(())
        },
        |w, h, hz| {
            assert_eq!((w, h, hz), (1720, 1080, Some(120)));
            polls += 1;
            polls >= 2
        },
        4,
        std::time::Duration::ZERO,
    )
    .unwrap();
    assert_eq!(verified, VddModeRefreshStatus::VerifiedInModeTable);
    assert!(verified.is_verified());
    assert_eq!(verified.as_str(), "verified_in_mode_table");
    assert_eq!(sent, vec![1]);
    assert_eq!(polls, 2);

    // Same (w,h) at wrong Hz never verifies -> XmlUpdatedOnly.
    let wrong_hz = refresh_and_verify_vdd_mode_with(
        1720,
        1080,
        Some(120),
        || Some(1),
        |c| {
            sent.push(c);
            Ok(())
        },
        |w, h, hz| w == 1720 && h == 1080 && hz == Some(60),
        3,
        std::time::Duration::ZERO,
    )
    .unwrap();
    assert_eq!(wrong_hz, VddModeRefreshStatus::XmlUpdatedOnly);

    // Mode never appears in live table -> XmlUpdatedOnly.
    let xml_only = refresh_and_verify_vdd_mode_with(
        1720,
        1080,
        None,
        || Some(2),
        |c| {
            sent.push(c);
            Ok(())
        },
        |_, _, _| false,
        3,
        std::time::Duration::ZERO,
    )
    .unwrap();
    assert_eq!(xml_only, VddModeRefreshStatus::XmlUpdatedOnly);
    assert!(!xml_only.is_verified());
    assert_eq!(xml_only.as_str(), "xml_updated_only");
    assert_eq!(sent, vec![1, 1, 2]);

    // XML verification helper confirms injected dynamic mode presence.
    let dir = temp_dir("vdd-verify-xml");
    let xml_path = dir.join("vdd_settings.xml");
    fs::write(
        &xml_path,
        "<vdd_settings><monitors><count>1</count></monitors><global></global><resolutions></resolutions></vdd_settings>",
    )
    .unwrap();
    assert!(!verify_vdd_mode_in_xml(&xml_path, 1720, 1080, Some(60)).unwrap());
    assert!(inject_vdd_dynamic_custom_mode_in_xml(&xml_path, 1721, 1081, Some(60), 4).unwrap());
    assert!(verify_vdd_mode_in_xml(&xml_path, 1720, 1080, Some(60)).unwrap());
    assert!(verify_vdd_mode_in_xml(&xml_path, 1720, 1080, None).unwrap());
    assert!(!verify_vdd_mode_in_xml(&xml_path, 1720, 1080, Some(120)).unwrap());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn build_1167_recovery_ps_script_uses_exact_mttvdd_hardware_match() {
    let dir = temp_dir("vdd-1167-script");
    let inf = dir.join("MttVDD.inf");
    fs::write(&inf, b"[Version]\n").unwrap();
    let script = vdd::build_1167_recovery_ps_script(
        Path::new(r"C:\Windows\System32\pnputil.exe"),
        r"ROOT\DISPLAY\0000",
        Some(&inf),
        None,
    );
    assert!(script.contains("^ROOT\\\\MttVDD$"));
    assert!(script.contains("^[A-Za-z0-9_.-]+$"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn verify_vdd_package_hashes_rejects_missing_or_tampered_files() {
    let dir = temp_dir("vdd-hash-check");
    let inf = dir.join("MttVDD.inf");
    let dll = dir.join("MttVDD.dll");
    let cat = dir.join("mttvdd.cat");
    fs::write(&inf, b"tampered inf").unwrap();
    fs::write(&dll, b"tampered dll").unwrap();
    fs::write(&cat, b"tampered cat").unwrap();
    let err = vdd::verify_vdd_package_hashes(&inf, false).unwrap_err();
    assert!(err.to_string().contains("SHA-256"));
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn cached_vdd_verification_rejects_untrusted_directory_and_unsigned_devcon() {
    let dir = temp_dir("vdd-cache-verify");
    let inf = dir.join("MttVDD.inf");
    let dll = dir.join("MttVDD.dll");
    let cat = dir.join("mttvdd.cat");
    let fake_devcon = dir.join("devcon.exe");
    fs::write(&inf, b"fake").unwrap();
    fs::write(&dll, b"fake").unwrap();
    fs::write(&cat, b"fake").unwrap();
    fs::write(&fake_devcon, b"not signed").unwrap();

    let ps = PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
    assert!(vdd::verify_trusted_vdd_cache_assets(&ps, &inf, false).is_err());
    assert!(!vdd::verify_microsoft_signed_executable(&fake_devcon));

    let pnputil = vdd::resolve_pnputil_path();
    assert!(pnputil.is_absolute(), "pnputil path must never be bare relative: {}", pnputil.display());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn prune_evicts_dynamic_then_curated_and_preserves_unmarked_user_entries() {
    let dir = temp_dir("vdd-prune-priority");
    let xml_path = dir.join("vdd_settings.xml");

    // 10 unmarked user entries + 3 curated + 2 dynamic = 15 entries (cap = 12).
    // Pruning should remove the 2 dynamic entries first, then 1 curated entry,
    // leaving all 10 unmarked user entries intact.
    let mut resolutions = String::new();
    for i in 0..10 {
        let w = 1100 + i * 20;
        let h = 700 + i * 10;
        resolutions.push_str(&format!(
            "  <resolution><width>{w}</width><height>{h}</height><refresh_rate>60</refresh_rate></resolution>\n"
        ));
    }
    resolutions.push_str(
        "  <resolution><width>1280</width><height>720</height><refresh_rate>60</refresh_rate></resolution>\n",
    );
    resolutions.push_str(
        "  <resolution><width>1920</width><height>1080</height><refresh_rate>60</refresh_rate></resolution>\n",
    );
    resolutions.push_str(
        "  <resolution><width>2560</width><height>1440</height><refresh_rate>60</refresh_rate></resolution>\n",
    );
    resolutions.push_str(
        "  <resolution><!-- piulink-dynamic-custom --><width>1720</width><height>1080</height><refresh_rate>60</refresh_rate></resolution>\n",
    );
    resolutions.push_str(
        "  <resolution><!-- piulink-dynamic-custom --><width>1820</width><height>1080</height><refresh_rate>60</refresh_rate></resolution>\n",
    );
    let xml = format!(
        "<vdd_settings><monitors><count>1</count></monitors><global></global><resolutions>\n{resolutions}</resolutions></vdd_settings>"
    );
    fs::write(&xml_path, xml).unwrap();

    // Calling ensure_vdd_resolution_in_xml with a new entry triggers pruning and stays <= 12.
    assert!(ensure_vdd_resolution_in_xml(&xml_path, 3000, 2000, Some(60)).unwrap());
    let after = fs::read_to_string(&xml_path).unwrap();
    assert_eq!(after.matches("<resolution>").count(), 12);
    assert!(!after.contains("piulink-dynamic-custom"));
    assert!(after.contains("<width>1100</width>"));
    assert!(after.contains("<width>3000</width>"));

    // All-unmarked user entries above cap must NOT be silently deleted.
    let mut user_only = String::new();
    for i in 0..14 {
        let w = 1020 + i * 20;
        let h = 720 + i * 10;
        user_only.push_str(&format!(
            "  <resolution><width>{w}</width><height>{h}</height><refresh_rate>60</refresh_rate></resolution>\n"
        ));
    }
    let user_xml = format!(
        "<vdd_settings><monitors><count>1</count></monitors><global><g_refresh_rate>60</g_refresh_rate></global><resolutions>\n{user_only}</resolutions></vdd_settings>"
    );
    fs::write(&xml_path, user_xml).unwrap();
    assert!(!ensure_vdd_resolution_in_xml(&xml_path, 3100, 2100, Some(60)).unwrap());
    let preserved = fs::read_to_string(&xml_path).unwrap();
    assert_eq!(preserved.matches("<resolution>").count(), 14);
    assert!(!preserved.contains("<width>3100</width>"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn finds_vbcable_setup_assets_and_classifies_vbcable_driver_desc() {
    assert_eq!(classify_device_name("VB-Audio Virtual Cable"), Some("mic"));
    assert!(super::mic_install::is_allowed_vbcable_download_url(
        "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip"
    ));
    assert!(!super::mic_install::is_allowed_vbcable_download_url(
        "http://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip"
    ));
    assert!(!super::mic_install::is_allowed_vbcable_download_url(
        "https://evil.example.com/vbcable.zip"
    ));

    let dir = temp_dir("vbcable-assets");
    fs::write(dir.join("VBCABLE_Setup.exe"), b"x86").unwrap();
    fs::write(dir.join("VBCABLE_Setup_x64.exe"), b"x64").unwrap();
    fs::write(dir.join("vbaudio_cable64_win10.sys"), b"sys-x64").unwrap();
    fs::write(dir.join("vbaudio_cable64arm_win10.sys"), b"sys-arm64").unwrap();
    fs::write(dir.join("vbaudio_cable64_win10.cat"), b"cat").unwrap();

    let x64 = super::mic_install::find_vbcable_setup_assets(&dir, false).unwrap();
    assert_eq!(x64.setup_exe.file_name().unwrap(), "VBCABLE_Setup_x64.exe");
    assert_eq!(
        x64.driver_sys.unwrap().file_name().unwrap(),
        "vbaudio_cable64_win10.sys"
    );
    assert_eq!(
        x64.driver_cat.unwrap().file_name().unwrap(),
        "vbaudio_cable64_win10.cat"
    );

    let arm64 = super::mic_install::find_vbcable_setup_assets(&dir, true).unwrap();
    assert_eq!(
        arm64.driver_sys.unwrap().file_name().unwrap(),
        "vbaudio_cable64arm_win10.sys"
    );

    let _ = fs::remove_dir_all(&dir);
}
