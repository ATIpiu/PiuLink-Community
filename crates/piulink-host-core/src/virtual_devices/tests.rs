use super::*;
use std::fs;
use std::path::PathBuf;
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
    assert_eq!(classify_device_name("IddSampleDriver"), Some("vdd"));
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
