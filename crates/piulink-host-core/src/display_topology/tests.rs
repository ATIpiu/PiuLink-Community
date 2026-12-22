use super::recovery::{
    expected_restore_monitor_paths, should_run_late_settle_pass,
    should_teardown_vdd_on_journal_restore,
};
use super::*;
use crate::companion::CompanionDisplay;
use crate::recovery::{DisplayRecoveryEntry, DisplayRecoveryJournal, SavedMonitorMode};

#[test]
fn selection_request_deserializes_aliases_and_validates() {
    let json = r#"{
        "deviceId": "2be77985-808d-4ab4-8d1a-4428aa45642c",
        "exclusive": true,
        "width": 2560,
        "height": 1600,
        "fps": 120,
        "gatherWindows": false,
        "scalePercent": 150,
        "enableVirtualDisplay": true
    }"#;
    let req: DisplaySelectionRequest = serde_json::from_str(json).unwrap();
    assert_eq!(
        req.display_id.as_deref(),
        Some("2be77985-808d-4ab4-8d1a-4428aa45642c")
    );
    assert_eq!(req.exclusive_display, Some(true));
    assert_eq!(req.width, Some(2560));
    assert_eq!(req.height, Some(1600));
    assert_eq!(req.refresh_rate, Some(120));
    assert_eq!(req.gather_windows, Some(false));
    assert_eq!(req.scale_percent, Some(150));
    assert_eq!(req.enable_virtual_display, Some(true));
    validate_selection_request(&req).unwrap();

    // Unpaired width/height fails validation.
    let bad_pair = DisplaySelectionRequest {
        width: Some(1920),
        ..Default::default()
    };
    assert!(validate_selection_request(&bad_pair).is_err());

    // Refresh rate lower bound is 15 Hz (aligned with client and stream session).
    let low_fps = DisplaySelectionRequest {
        refresh_rate: Some(14),
        ..Default::default()
    };
    assert!(validate_selection_request(&low_fps).is_err());
    let min_fps = DisplaySelectionRequest {
        refresh_rate: Some(15),
        ..Default::default()
    };
    assert!(validate_selection_request(&min_fps).is_ok());

    // Unsupported DPI scale fails validation.
    let bad_scale = DisplaySelectionRequest {
        scale_percent: Some(133),
        ..Default::default()
    };
    assert!(validate_selection_request(&bad_scale).is_err());

    // Managed virtual display cannot be selected with exclusive=false.
    let bad_managed = DisplaySelectionRequest {
        display_id: Some(MANAGED_VIRTUAL_DISPLAY_ID.to_string()),
        exclusive_display: Some(false),
        ..Default::default()
    };
    assert!(apply_display_selection(&bad_managed, None).is_err());
}

#[test]
fn dpi_scale_relative_math_matches_windows_display_config() {
    // Suppose recommended = 150% (index 2 => min_relative = -2), current = 200% (cur_relative = +2), max = 300% (max_relative = +5)
    let info = compute_dpi_scale_info(-2, 2, 5);
    assert_eq!(info.recommended_percent, 150);
    assert_eq!(info.current_percent, 200);
    assert_eq!(
        info.supported_percents,
        vec![100, 125, 150, 175, 200, 225, 250, 300]
    );
}

#[test]
fn closest_refresh_mode_and_output_key_match_csharp_contract() {
    let candidates = vec![(1920, 1080, 60), (1920, 1080, 120), (1920, 1080, 144)];
    assert_eq!(
        select_closest_refresh_mode(&candidates, 120),
        Some((1920, 1080, 120))
    );
    assert_eq!(
        select_closest_refresh_mode(&candidates, 100),
        Some((1920, 1080, 120))
    );
    assert_eq!(
        select_closest_refresh_mode(&candidates, 90),
        Some((1920, 1080, 60))
    );

    let k1 = output_key(r"\\?\display#mttvdd#1");
    let k2 = output_key(r"\\?\DISPLAY#MTTVDD#1");
    assert_eq!(k1.len(), 64);
    assert_eq!(k1, k2);
    assert!(k1.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));
}

#[test]
fn plan_disable_display_removes_only_target_and_protects_last_active_display() {
    let dual = vec![
        r"\\.\DISPLAY1".to_string(),
        r"\\.\DISPLAY2".to_string(),
    ];
    let remaining = plan_disable_display(dual, r"\\.\display2", |s| s.clone()).unwrap();
    assert_eq!(remaining, vec![r"\\.\DISPLAY1".to_string()]);

    let triple = vec![
        r"\\.\DISPLAY1".to_string(),
        r"\\.\DISPLAY2".to_string(),
        r"\\.\DISPLAY3".to_string(),
    ];
    let remaining = plan_disable_display(triple, r"\\.\DISPLAY2", |s| s.clone()).unwrap();
    assert_eq!(
        remaining,
        vec![r"\\.\DISPLAY1".to_string(), r"\\.\DISPLAY3".to_string()]
    );

    // Must refuse to disable the last remaining active display.
    let single = vec![r"\\.\DISPLAY1".to_string()];
    let err = plan_disable_display(single, r"\\.\DISPLAY1", |s| s.clone())
        .unwrap_err()
        .to_string();
    assert!(err.contains("output_protected"), "unexpected error: {err}");

    // Must refuse when the target display is not active.
    let dual2 = vec![
        r"\\.\DISPLAY1".to_string(),
        r"\\.\DISPLAY2".to_string(),
    ];
    let err = plan_disable_display(dual2, r"\\.\DISPLAY9", |s| s.clone())
        .unwrap_err()
        .to_string();
    assert!(err.contains("output_unavailable"), "unexpected error: {err}");
}

#[cfg(windows)]
#[test]
fn ccd_source_mode_position_shift_preserves_other_fields_and_negative_coords() {
    let mut modes = vec![
        win32_dc::make_test_mode(1, 0, 0),
        win32_dc::make_test_mode(2, 999, 999),
        win32_dc::make_test_mode(1, 2560, -360),
    ];
    let target_before = modes[1].data;
    let (ox, oy) = win32_dc::source_mode_position(&modes[2]);
    assert_eq!((ox, oy), (2560, -360));

    win32_dc::shift_source_mode_positions(&mut modes, ox, oy);
    assert_eq!(win32_dc::source_mode_position(&modes[0]), (-2560, 360));
    assert_eq!(win32_dc::source_mode_position(&modes[2]), (0, 0));
    // Non-source mode (info_type == 2) must be untouched.
    assert_eq!(modes[1].data, target_before);
    // Adjacent 32-bit halves in data[1] low and data[2] high must be untouched.
    assert_eq!(modes[0].data[1] & 0xFFFF_FFFF, 0xAABB_CCDD);
    assert_eq!(modes[0].data[2] >> 32, 0xEEFF_0011);
    assert_eq!(modes[2].data[1] & 0xFFFF_FFFF, 0xAABB_CCDD);
    assert_eq!(modes[2].data[2] >> 32, 0xEEFF_0011);
}

#[test]
fn super_screen_exit_preserves_preexisting_virtual_display() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-super-screen-preexisting-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Pre-existing virtual display recorded in journal -> must NOT tear down on exit.
    let journal_pre = DisplayRecoveryJournal::new(dir.join("preexisting.json"));
    let entry_pre = journal_pre
        .begin_session_with_details(
            vec![r"\\.\DISPLAY1".to_string()],
            true,
            vec![],
            Some(true),
            vec![],
            true,
        )
        .unwrap();
    assert!(entry_pre.virtual_was_preexisting);
    let reloaded_pre = journal_pre.load_pending().unwrap();
    assert!(reloaded_pre.virtual_was_preexisting);
    assert!(!should_teardown_virtual_on_super_screen_exit(
        true,
        Some(&reloaded_pre),
    ));
    // Even if in-memory flag was lost (e.g. host restart), journal preserves it.
    assert!(!should_teardown_virtual_on_super_screen_exit(
        false,
        Some(&reloaded_pre),
    ));

    // 2. Virtual display was NOT pre-existing -> exit should tear down temporary VDD.
    let journal_temp = DisplayRecoveryJournal::new(dir.join("temporary.json"));
    let entry_temp = journal_temp
        .begin_session_with_details(
            vec![r"\\.\DISPLAY1".to_string()],
            true,
            vec![],
            Some(false),
            vec![],
            true,
        )
        .unwrap();
    assert!(!entry_temp.virtual_was_preexisting);
    assert!(should_teardown_virtual_on_super_screen_exit(
        false,
        Some(&entry_temp),
    ));
    // In-memory preexisting flag alone also protects against teardown.
    assert!(!should_teardown_virtual_on_super_screen_exit(true, None));
    // No preexisting flag and no journal -> teardown allowed.
    assert!(should_teardown_virtual_on_super_screen_exit(false, None));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn select_physical_target_never_returns_virtual_and_respects_priority() {
    let make_disp = |id: &str, win: &str, primary: bool, is_virtual: bool| CompanionDisplay {
        capture_index: 0,
        device_id: id.to_string(),
        name: format!("Display {id}"),
        windows_name: win.to_string(),
        session_output_key: None,
        width: 3840,
        height: 2160,
        refresh_rate: 60,
        is_primary: primary,
        is_selected: false,
        is_virtual,
        bounds: None,
        modes: vec![],
        scale_percent: None,
        scale_options: vec![],
    };

    // 1. Only virtual display present -> MUST return None (never fall back to virtual).
    let virtual_only = vec![make_disp("vdd-1", r"\\.\DISPLAY3", true, true)];
    assert!(select_physical_target(&virtual_only, None, None, &[]).is_none());
    assert!(select_physical_target(&virtual_only, Some("vdd-1"), None, &[]).is_none());

    // 2. Virtual primary + 2 physical displays -> picks saved primary hardware path first.
    let mixed = vec![
        make_disp("vdd-1", r"\\.\DISPLAY3", true, true),
        make_disp("phys-2k", r"\\.\DISPLAY2", false, false),
        make_disp("phys-4k", r"\\.\DISPLAY1", false, false),
    ];
    let picked = select_physical_target(
        &mixed,
        None,
        Some(r"\\.\DISPLAY1"),
        &[r"\\.\DISPLAY2".to_string()],
    )
    .unwrap();
    assert_eq!(picked.device_id, "phys-4k");
    assert!(!picked.is_virtual);

    // 3. Explicit target ID overrides saved primary, but ignores virtual IDs.
    let explicit = select_physical_target(
        &mixed,
        Some("phys-2k"),
        Some(r"\\.\DISPLAY1"),
        &[r"\\.\DISPLAY1".to_string()],
    )
    .unwrap();
    assert_eq!(explicit.device_id, "phys-2k");

    let ignored_virtual = select_physical_target(
        &mixed,
        Some("vdd-1"),
        Some(r"\\.\DISPLAY1"),
        &[],
    )
    .unwrap();
    assert_eq!(ignored_virtual.device_id, "phys-4k");
}

#[test]
fn undersized_physical_display_detection_prevents_upscaling() {
    let make_disp = |w: u32, h: u32, hz: u32, is_virtual: bool| CompanionDisplay {
        capture_index: 0,
        device_id: "phys-4k".to_string(),
        name: "4K Monitor".to_string(),
        windows_name: r"\\.\DISPLAY1".to_string(),
        session_output_key: None,
        width: w,
        height: h,
        refresh_rate: hz,
        is_primary: true,
        is_selected: false,
        is_virtual,
        bounds: None,
        modes: vec![],
        scale_percent: None,
        scale_options: vec![],
    };

    let modes_with_2k_and_4k = vec![
        (1920, 1080, 60),
        (2560, 1440, 60),
        (2560, 1440, 144),
        (3840, 2160, 60),
        (3840, 2160, 144),
    ];

    // 1. Virtual display -> never touched by physical upscale-prevention helper.
    let virt = make_disp(1920, 1080, 60, true);
    assert_eq!(
        plan_undersized_physical_display_mode(&virt, 2560, 1440, Some(60), &modes_with_2k_and_4k),
        None
    );

    // 2. Physical 4K monitor already at 3840x2160 -> no resize needed for 2560x1440 stream.
    let phys_4k = make_disp(3840, 2160, 144, false);
    assert_eq!(
        plan_undersized_physical_display_mode(&phys_4k, 2560, 1440, Some(60), &modes_with_2k_and_4k),
        None
    );

    // 3. Physical 4K monitor stuck at 1920x1080, client requests 2560x1440@60 -> picks exact 2560x1440@60.
    let stuck_1080p = make_disp(1920, 1080, 60, false);
    assert_eq!(
        plan_undersized_physical_display_mode(
            &stuck_1080p,
            2560,
            1440,
            Some(60),
            &modes_with_2k_and_4k
        ),
        Some((2560, 1440, 60))
    );

    // 4. Physical 4K monitor stuck at 1920x1080, EDID lacks exact 2560x1440 -> falls back to highest native 3840x2160.
    let modes_no_2k = vec![(1920, 1080, 60), (3840, 2160, 60), (3840, 2160, 144)];
    assert_eq!(
        plan_undersized_physical_display_mode(&stuck_1080p, 2560, 1440, Some(120), &modes_no_2k),
        Some((3840, 2160, 144))
    );

    // 5. Native 1080p monitor already at its max 1920x1080 -> returns None (cannot go higher).
    let modes_1080p_only = vec![(1280, 720, 60), (1920, 1080, 60)];
    assert_eq!(
        plan_undersized_physical_display_mode(
            &stuck_1080p,
            2560,
            1440,
            Some(60),
            &modes_1080p_only
        ),
        None
    );

    // 6. Zero dimensions -> None.
    assert_eq!(
        plan_undersized_physical_display_mode(&stuck_1080p, 0, 1440, Some(60), &modes_with_2k_and_4k),
        None
    );
}

#[test]
fn saved_monitor_mode_matching_respects_resolution_and_refresh_tolerance() {
    let saved = SavedMonitorMode {
        monitor_device_path: r"\\?\DISPLAY#DELA1B2#4&1234".to_string(),
        windows_name: r"\\.\DISPLAY1".to_string(),
        width: 3840,
        height: 2160,
        refresh_rate: 60,
        position_x: None,
        position_y: None,
    };
    assert!(mode_already_matches(3840, 2160, 60, &saved));
    assert!(mode_already_matches(3840, 2160, 59, &saved));
    assert!(!mode_already_matches(3840, 2160, 144, &saved));
    assert!(!mode_already_matches(1920, 1080, 60, &saved));

    let any_hz = SavedMonitorMode {
        refresh_rate: 0,
        ..saved
    };
    assert!(mode_already_matches(3840, 2160, 144, &any_hz));
}

#[test]
fn restore_helpers_cover_monitor_modes_vdd_teardown_and_late_settle() {
    let base_entry = DisplayRecoveryEntry {
        session_id: uuid::Uuid::new_v4(),
        started_at: "2026-12-14T00:00:00Z".to_string(),
        physical_displays: vec![],
        virtual_display_active: false,
        window_placements: vec![],
        vdd_initially_enabled: None,
        display_scales: vec![],
        super_screen_active: false,
        virtual_was_preexisting: false,
        primary_monitor_path: None,
        monitor_scales: vec![],
        monitor_modes: vec![],
        fault_attempts: 0,
    };

    // Empty entry -> no expected paths, no late-settle pass, no VDD teardown.
    assert!(expected_restore_monitor_paths(&base_entry).is_empty());
    assert!(!should_run_late_settle_pass(&base_entry));
    assert!(!should_teardown_vdd_on_journal_restore(&base_entry));

    // Expected paths deduplicate case-insensitively across primary, scales, and modes.
    let entry_with_modes = DisplayRecoveryEntry {
        primary_monitor_path: Some(r"\\?\DISPLAY#HKC2727#1".to_string()),
        monitor_scales: vec![
            (r"\\?\display#hkc2727#1".to_string(), 150),
            ("  ".to_string(), 100),
        ],
        monitor_modes: vec![
            SavedMonitorMode {
                monitor_device_path: r"\\?\DISPLAY#HKC2727#1".to_string(),
                windows_name: r"\\.\DISPLAY2".to_string(),
                width: 3840,
                height: 2160,
                refresh_rate: 160,
                position_x: None,
                position_y: None,
            },
            SavedMonitorMode {
                monitor_device_path: r"\\?\DISPLAY#SKG2770#1".to_string(),
                windows_name: r"\\.\DISPLAY1".to_string(),
                width: 2560,
                height: 1440,
                refresh_rate: 60,
                position_x: None,
                position_y: None,
            },
        ],
        ..base_entry.clone()
    };
    let paths = expected_restore_monitor_paths(&entry_with_modes);
    assert_eq!(
        paths,
        vec![r"\\?\DISPLAY#HKC2727#1", r"\\?\DISPLAY#SKG2770#1"]
    );
    assert!(should_run_late_settle_pass(&entry_with_modes));

    // Entry with only monitor_modes (no primary_monitor_path/monitor_scales) still runs late-settle.
    let modes_only = DisplayRecoveryEntry {
        monitor_modes: vec![SavedMonitorMode {
            monitor_device_path: r"\\?\DISPLAY#HKC2727#1".to_string(),
            windows_name: r"\\.\DISPLAY2".to_string(),
            width: 3840,
            height: 2160,
            refresh_rate: 160,
            position_x: None,
            position_y: None,
        }],
        ..base_entry.clone()
    };
    assert!(should_run_late_settle_pass(&modes_only));

    // VDD teardown decision respects preexisting flag and handles vdd_initially_enabled == None.
    let pre = DisplayRecoveryEntry {
        virtual_was_preexisting: true,
        vdd_initially_enabled: Some(false),
        super_screen_active: true,
        ..base_entry.clone()
    };
    assert!(!should_teardown_vdd_on_journal_restore(&pre));

    let init_enabled = DisplayRecoveryEntry {
        vdd_initially_enabled: Some(true),
        super_screen_active: true,
        ..base_entry.clone()
    };
    assert!(!should_teardown_vdd_on_journal_restore(&init_enabled));

    let init_disabled = DisplayRecoveryEntry {
        vdd_initially_enabled: Some(false),
        ..base_entry.clone()
    };
    assert!(should_teardown_vdd_on_journal_restore(&init_disabled));

    let super_screen_no_vdd_flag = DisplayRecoveryEntry {
        super_screen_active: true,
        ..base_entry.clone()
    };
    assert!(should_teardown_vdd_on_journal_restore(&super_screen_no_vdd_flag));

    let virtual_active_no_vdd_flag = DisplayRecoveryEntry {
        virtual_display_active: true,
        ..base_entry
    };
    assert!(should_teardown_vdd_on_journal_restore(&virtual_active_no_vdd_flag));

    // Active virtual display detection only triggers when a virtual display is actually attached.
    let phys_only = vec![CompanionDisplay {
        capture_index: 0,
        device_id: "phys-1".to_string(),
        name: "G27M7Pro".to_string(),
        windows_name: r"\\.\DISPLAY2".to_string(),
        session_output_key: None,
        width: 3840,
        height: 2160,
        refresh_rate: 160,
        is_primary: true,
        is_selected: false,
        is_virtual: false,
        bounds: None,
        modes: vec![],
        scale_percent: Some(150),
        scale_options: vec![],
    }];
    assert!(!detect_active_virtual_display(&phys_only));

    let mut with_virt = phys_only;
    with_virt.push(CompanionDisplay {
        capture_index: 1,
        device_id: "vdd-1".to_string(),
        name: "VDD by MTT".to_string(),
        windows_name: r"\\.\DISPLAY3".to_string(),
        session_output_key: None,
        width: 1920,
        height: 1080,
        refresh_rate: 60,
        is_primary: false,
        is_selected: false,
        is_virtual: true,
        bounds: None,
        modes: vec![],
        scale_percent: Some(100),
        scale_options: vec![],
    });
    assert!(detect_active_virtual_display(&with_virt));
}

#[cfg(windows)]
#[test]
fn physical_restore_prioritizes_saved_primary_and_uses_safe_ccd_database_flags() {
    let mut routes = vec![
        ("source0", r"\\?\DISPLAY#SEC2K#1"),
        ("source1", r"\\?\DISPLAY#PRI4K#2"),
        ("source2", r"\\?\DISPLAY#THIRD#3"),
    ];
    win32_dc::prioritize_primary_paths(&mut routes, Some(r"\\?\display#pri4k#2"), |item| {
        item.1.to_string()
    });
    assert_eq!(routes[0].0, "source1");
    assert_eq!(routes[1].0, "source0");
    assert_eq!(routes[2].0, "source2");

    // Verify Win32 CCD database lookup flags:
    // SDC_TOPOLOGY_SUPPLIED (0x0010) | SDC_ALLOW_PATH_ORDER_CHANGES (0x2000),
    // and strictly NEVER SDC_SAVE_TO_DATABASE (0x0200) or SDC_FORCE_MODE_ENUMERATION (0x1000).
    let flags = win32_dc::database_restore_flags();
    assert_eq!(flags, 0x0010 | 0x2000);
    assert_eq!(flags & 0x0200, 0);
    assert_eq!(flags & 0x1000, 0);
}

#[test]
fn clamp_window_rect_brings_offscreen_and_oversized_windows_into_work_area() {
    // 1. Window already inside 1920x1040 work area -> untouched (None).
    assert_eq!(
        mode_ops::clamp_window_rect_to_work_area(100, 80, 1100, 780, 0, 0, 1920, 1040),
        None
    );

    // 2. Window from left secondary monitor (-2000, 120, -1000, 820) -> clamped to x=0, keeps size 1000x700.
    assert_eq!(
        mode_ops::clamp_window_rect_to_work_area(-2000, 120, -1000, 820, 0, 0, 1920, 1040),
        Some((0, 120, 1000, 700))
    );

    // 3. Oversized window from 4K monitor (2200x1400) on 1280x672 Super Screen -> shrunk & placed at (0,0).
    assert_eq!(
        mode_ops::clamp_window_rect_to_work_area(500, 200, 2700, 1600, 0, 0, 1280, 672),
        Some((0, 0, 1280, 672))
    );

    // 4. Partially off right/bottom edge -> pulled inside while keeping original size.
    assert_eq!(
        mode_ops::clamp_window_rect_to_work_area(1500, 600, 2300, 1200, 0, 0, 1920, 1040),
        Some((1120, 440, 800, 600))
    );
}

#[test]
fn window_identity_checks_pid_tid_class_and_legacy_records() {
    let rec = crate::recovery::WindowPlacementRecord {
        hwnd: 0x1234,
        title: "Editor".to_string(),
        left: 100,
        top: 100,
        right: 900,
        bottom: 700,
        pid: 4242,
        tid: 777,
        class_name: "Chrome_WidgetWin_1".to_string(),
        ..Default::default()
    };
    assert!(mode_ops::window_identity_matches(
        &rec,
        4242,
        777,
        "Chrome_WidgetWin_1"
    ));
    assert!(!mode_ops::window_identity_matches(
        &rec,
        9999,
        777,
        "Chrome_WidgetWin_1"
    ));
    assert!(!mode_ops::window_identity_matches(
        &rec,
        4242,
        777,
        "Notepad"
    ));
    assert!(mode_ops::window_identity_matches(
        &rec,
        4242,
        888,
        "chrome_widgetwin_1"
    ));

    // Legacy record without PID verifies class_name when present.
    let legacy = crate::recovery::WindowPlacementRecord {
        hwnd: 0x5678,
        title: "Legacy".to_string(),
        left: 0,
        top: 0,
        right: 800,
        bottom: 600,
        ..Default::default()
    };
    assert!(mode_ops::window_identity_matches(&legacy, 123, 456, "Any"));
}

#[test]
fn borderless_fullscreen_detection_distinguishes_games_from_normal_windows() {
    const WS_CAPTION: u32 = 0x00C0_0000;
    const WS_POPUP: u32 = 0x8000_0000;
    const WS_THICKFRAME: u32 = 0x0004_0000;
    let bounds = (0, 0, 1920, 1080);

    assert!(mode_ops::is_borderless_fullscreen(
        WS_POPUP,
        (0, 0, 1920, 1080),
        bounds
    ));
    assert!(mode_ops::is_borderless_fullscreen(
        0,
        (1, 1, 1919, 1079),
        bounds
    ));
    assert!(!mode_ops::is_borderless_fullscreen(
        WS_CAPTION | WS_THICKFRAME,
        (0, 0, 1920, 1080),
        bounds
    ));
    assert!(!mode_ops::is_borderless_fullscreen(
        WS_POPUP,
        (0, 0, 1280, 720),
        bounds
    ));
}

#[test]
fn resolve_restore_target_rect_validates_monitor_presence_and_visibility() {
    let mon_a = r"\\?\DISPLAY#MONA#1".to_string();
    let mon_b = r"\\?\DISPLAY#MONB#1".to_string();
    let active = vec![
        (Some(mon_a.clone()), (0, 0, 1920, 1040)),
        (Some(mon_b.clone()), (1920, 0, 3840, 1040)),
    ];

    // Window on online monitor A with normal rect from WINDOWPLACEMENT.
    let rec_a = crate::recovery::WindowPlacementRecord {
        hwnd: 1,
        show_cmd: 3, // maximized
        normal_left: 100,
        normal_top: 100,
        normal_right: 1100,
        normal_bottom: 700,
        monitor_device_path: Some(mon_a),
        ..Default::default()
    };
    assert_eq!(
        mode_ops::resolve_restore_target_rect(&rec_a, &active),
        Some((100, 100, 1100, 700))
    );

    // Window on offline monitor C -> None (never push to offline coords).
    let rec_offline = crate::recovery::WindowPlacementRecord {
        hwnd: 2,
        left: 4000,
        top: 100,
        right: 4800,
        bottom: 700,
        monitor_device_path: Some(r"\\?\DISPLAY#MONC#1".to_string()),
        ..Default::default()
    };
    assert_eq!(
        mode_ops::resolve_restore_target_rect(&rec_offline, &active),
        None
    );

    // Off-workarea rect on online monitor B gets clamped into B's work area.
    let rec_b_shifted = crate::recovery::WindowPlacementRecord {
        hwnd: 3,
        left: 4000,
        top: 100,
        right: 4800,
        bottom: 700,
        monitor_device_path: Some(mon_b),
        ..Default::default()
    };
    assert_eq!(
        mode_ops::resolve_restore_target_rect(&rec_b_shifted, &active),
        Some((3040, 100, 3840, 700))
    );

    // Secondary monitor window is still considered visible (not dragged to primary by gather).
    let work_areas = vec![(0, 0, 1920, 1040), (1920, 0, 3840, 1040)];
    assert!(mode_ops::is_rect_visible_on_any_monitor(
        (2000, 100, 3000, 800),
        &work_areas
    ));
    assert!(!mode_ops::is_rect_visible_on_any_monitor(
        (5000, 100, 5800, 800),
        &work_areas
    ));
}

#[test]
fn window_placement_record_deserializes_legacy_json_without_extended_fields() {
    let legacy = serde_json::json!({
        "hwnd": 12345,
        "title": "Old Record",
        "left": 10,
        "top": 20,
        "right": 810,
        "bottom": 620
    });
    let rec: crate::recovery::WindowPlacementRecord =
        serde_json::from_value(legacy).expect("legacy WindowPlacementRecord must deserialize");
    assert_eq!(rec.hwnd, 12345);
    assert_eq!(rec.pid, 0);
    assert_eq!(rec.tid, 0);
    assert!(rec.class_name.is_empty());
    assert_eq!(rec.show_cmd, 0);
    assert_eq!(rec.monitor_device_path, None);
    assert_eq!(rec.dpi, 0);
}

#[test]
fn select_closest_virtual_fallback_mode_handles_unlisted_resolutions() {
    let pc2025_vdd_modes = vec![
        (1920, 1080, 60),
        (1920, 1080, 120),
        (1920, 1080, 165),
        (2560, 1440, 60),
        (2560, 1440, 100),
        (2800, 1260, 60),
        (3168, 1440, 60),
        (3200, 1440, 60),
        (3840, 2160, 60),
    ];

    // Exact resolution with unsupported fps -> nearest fps (higher preferred on near tie).
    assert_eq!(
        selection::select_closest_virtual_fallback_mode(&pc2025_vdd_modes, 1920, 1080, Some(144)),
        Some((1920, 1080, 165))
    );
    // Missing 16:9 resolution (720p) -> closest 16:9 >= requested area (1080p@60).
    assert_eq!(
        selection::select_closest_virtual_fallback_mode(&pc2025_vdd_modes, 1280, 720, Some(60)),
        Some((1920, 1080, 60))
    );
    // Phone ultrawide resolution (2400x1080, ~2.22 aspect) -> matches 2800x1260 (~2.22 aspect).
    assert_eq!(
        selection::select_closest_virtual_fallback_mode(&pc2025_vdd_modes, 2400, 1080, Some(60)),
        Some((2800, 1260, 60))
    );
    // Empty modes -> None.
    assert_eq!(
        selection::select_closest_virtual_fallback_mode(&[], 1920, 1080, Some(60)),
        None
    );
}
