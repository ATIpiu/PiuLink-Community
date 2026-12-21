use crate::common::{temp_root, SAMPLE_NIRI_OUTPUTS, SAMPLE_XRANDR};
use piulink_client_app::DisplaySelectionRequest;
use piulink_linux_host::display::{
    build_companion_inventory, parse_mutter_display_state, parse_niri_outputs_json,
    parse_xrandr_query, plan_display_selection, select_xrandr_display, DisplayBackend,
    DisplayRestoreJournal,
};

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
fn mutter_display_config_parser_extracts_physical_and_virtual_monitors() {
    let sample = r#"(uint32 1, [(('eDP-1', 'CSO', '0x076d', '0x00000000'), [('2560x1600@59.994', 2560, 1600, 59.994, 1.66, [1.0, 2.0], {'is-current': <true>, 'is-preferred': <true>}), ('1920x1080@59.994', 1920, 1080, 59.994, 1.25, [1.0], {})], {}), (('Virtual-1', 'VKMS', '0x0001', '0x0'), [('1920x1080@60.000', 1920, 1080, 60.0, 1.0, [1.0], {'is-current': <true>})], {})], [], {})"#;
    let displays = parse_mutter_display_state(sample);
    assert_eq!(displays.len(), 2);
    assert_eq!(displays[0].connector, "eDP-1");
    assert_eq!(displays[0].width, 2560);
    assert_eq!(displays[0].height, 1600);
    assert_eq!(displays[0].refresh_rate, 60);
    assert!(!displays[0].is_virtual);
    assert!(displays[0].is_primary);
    assert_eq!(displays[1].connector, "Virtual-1");
    assert!(displays[1].is_virtual);
    assert_eq!(displays[1].width, 1920);
    assert_eq!(displays[1].height, 1080);

    let inv = build_companion_inventory(&displays, None);
    assert!(inv.supports_virtual_desktop_resize);
    assert!(inv.supports_session_displays);
    assert!(inv.exclusive_display);
    assert!(inv.virtual_resolutions.iter().any(|r| r.width == 1920 && r.height == 1080));
}
