use super::display::{
    capture_display_items, display_menu_payload, display_state_revision, parse_display_items,
    pending_capture_target, DisplayItem, DISPLAY_TEST_LOCK,
};
use super::menu::menu_action;
use super::theme::{
    BITRATES, BITRATE, BORDERLESS_WINDOW_MENU_ITEM, BUTTONS, COMPACT_MENU_ITEM, DISPLAY_APPLIED,
    DISPLAY_FAILED, DISPLAY_MODE, HEIGHT, REFRESH_DISPLAY_MENU, WIDTH,
};
use super::*;

#[test]
fn plan_b_drawer_layout_surface_and_hot_apply_toast_match_spec() {
    let _guard = DISPLAY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // Operation logic: Left = menu/drawer, Right = shortcut rail.
    // Standard 1280x720 desktop: 42% = 537px (within 420..=560), 22px radius, 16px left margin
    let std_layout = compute_drawer_layout(1280, 720);
    assert_eq!(std_layout.width, 537);
    assert_eq!(std_layout.radius, 22);
    assert_eq!(std_layout.margin, 16);
    assert_eq!(std_layout.x, 16);

    let std_rail = compute_shortcut_rail_layout(1280, 720);
    assert_eq!(std_rail.x, 1280 - PLAN_B_SHORTCUT_RAIL_WIDTH_PX - 16);
    assert!(std_rail.x > std_layout.x + std_layout.width);

    // Ultrawide 2560x1080: clamped to 560px max, 20px left margin
    let wide_layout = compute_drawer_layout(2560, 1080);
    assert_eq!(wide_layout.width, 560);
    assert_eq!(wide_layout.margin, 20);
    assert_eq!(wide_layout.x, 20);

    // Narrow <920px: 75% width, 12px margin
    let narrow_layout = compute_drawer_layout(800, 600);
    assert_eq!(narrow_layout.width, 600);
    assert_eq!(narrow_layout.margin, 12);
    assert_eq!(narrow_layout.x, 12);

    // Mist-Teal IDE Glass palette & 4-action / 4-tab cockpit constants
    assert_eq!(PLAN_B_SURFACE_DEEP, 0xff0e151b);
    assert_eq!(PLAN_B_BAR_BG, 0xff16222b);
    assert_eq!(PLAN_B_CARD_BG, 0xff1c2a33);
    assert_eq!(PLAN_B_ACCENT_GLACIER, 0xff8ec5d0);
    assert_eq!(PLAN_B_ON_GLACIER, 0xff0f1c22);
    assert_eq!(PLAN_B_TEXT_PRIMARY, 0xfff1f5f9);
    assert_eq!(PLAN_B_TEXT_SECONDARY, 0xffb8cbd9);
    assert_eq!(PLAN_B_DANGER_TEXT, 0xfff87171);
    assert_eq!(
        PLAN_B_QUICK_ACTIONS.map(|(_, zh, _)| zh),
        ["键盘", "切屏", "HUD", "触控板"]
    );
    assert_eq!(
        PLAN_B_COCKPIT_TABS.map(|(_, zh, _)| zh),
        ["屏幕", "输入", "连接", "会话"]
    );

    // Drawer pixel surface: transparent 22px corner, Mist-Teal bg, Glacier bar, 4-action quick
    // strip (`#1C2A33`), 4-tab active Glacier pill, Bento card, and rose-coral exit pill.
    let mut buf = vec![0u32; (420 * 320) as usize];
    assert!(unsafe { pl_client_stream_drawer_draw(buf.as_mut_ptr(), 420, 320) });
    assert_eq!(buf[0], 0x00000000);
    assert_eq!(buf[18 * 420 + 30], PLAN_B_ACCENT_GLACIER);
    assert_eq!(buf[54 * 420 + 100], PLAN_B_HAIRLINE);
    assert_eq!(buf[80 * 420 + 30], PLAN_B_CARD_BG);
    assert_eq!(buf[140 * 420 + 30], PLAN_B_ACCENT_GLACIER);
    assert_eq!(buf[190 * 420 + 40], PLAN_B_CARD_BG);
    assert_eq!(buf[280 * 420 + 40], PLAN_B_DANGER_BG);
    assert_eq!(buf[60 * 420 + 100], PLAN_B_BAR_BG);

    // 2.2s non-disconnecting hot-apply toast pill
    assert_eq!(PLAN_B_TOAST_DURATION_MS, 2200);
    let msg = b"1440p 120Hz applied\0";
    assert!(unsafe { pl_client_stream_toast_push(msg.as_ptr().cast()) });
    let mut out = [0u8; 64];
    let len = unsafe { pl_client_stream_toast_active(out.as_mut_ptr().cast(), out.len()) };
    assert_eq!(&out[..len], b"1440p 120Hz applied");
}

#[test]
fn maps_display_and_quality_commands_without_aliasing() {
    assert_eq!(
        menu_action(11),
        MenuAction {
            kind: DISPLAY_MODE,
            value: -1920
        }
    );
    assert_eq!(
        menu_action(25),
        MenuAction {
            kind: DISPLAY_MODE,
            value: 120
        }
    );
    assert_eq!(
        menu_action(30),
        MenuAction {
            kind: BITRATE,
            value: 0
        }
    );
    assert_eq!(
        menu_action(41),
        MenuAction {
            kind: BITRATE,
            value: -1
        }
    );
    assert_eq!(menu_action(99), MenuAction::default());
    assert_eq!(
        menu_action(COMPACT_MENU_ITEM),
        MenuAction {
            kind: TOGGLE_COMPACT,
            value: 0
        }
    );
    assert_eq!(
        menu_action(BORDERLESS_WINDOW_MENU_ITEM),
        MenuAction {
            kind: TOGGLE_BORDERLESS_WINDOW,
            value: 0
        }
    );
    assert_eq!(
        menu_action(42),
        MenuAction {
            kind: DISPLAY_MODE,
            value: REFRESH_DISPLAY_MENU
        }
    );
    assert_eq!(
        menu_action(1024),
        MenuAction {
            kind: DISPLAY_MODE,
            value: 1024
        }
    );
}

#[test]
fn validates_complete_monitor_snapshots_before_replacing_them() {
    let line = br#"{"command":"displayMenuSnapshot","data":"1000,1,1,E698BEE7A4BAE599A82631;1001,2,0,313932307831303830","protocolVersion":1}"#;
    let items = parse_display_items(display_menu_payload(line).unwrap()).unwrap();
    assert_eq!(
        items[0],
        DisplayItem {
            token: 1000,
            desktop: false,
            current: true,
            title: "显示器&1".to_owned()
        }
    );
    assert_eq!(
        items[1],
        DisplayItem {
            token: 1001,
            desktop: true,
            current: false,
            title: "1920x1080".to_owned()
        }
    );
    assert_eq!(parse_display_items(b""), Some(Vec::new()));
    for malformed in [
        &b"999,1,1,41"[..],
        b"1000,1,2,41",
        b"1000,1,1,4",
        b"1000,1,1,00",
        b"1000,2,0,ff",
        b"1000,1,1,41;1000,2,1,42",
    ] {
        assert_eq!(parse_display_items(malformed), None);
    }
    assert!(display_menu_payload(
        br#"{"command":"displayMenuSnapshot","data":"","protocolVersion":2}"#
    )
    .is_none());
}

#[test]
fn hits_only_visible_button_rectangles() {
    let left = (1280 - WIDTH) / 2;
    assert_eq!(pl_client_stream_bar_hit(1280, left + 85, 5), 1);
    assert_eq!(pl_client_stream_bar_hit(1280, left + 207, 5), 0);
    assert_eq!(pl_client_stream_bar_hit(1280, left + 212, 36), 2);
    assert_eq!(pl_client_stream_bar_hit(1280, left + 212, 37), 0);
    assert_eq!(pl_client_stream_bar_hit(200, 100, 5), 0);
    assert_eq!(pl_client_stream_bar_hit(1280, i32::MIN, 5), 0);
}

#[test]
fn draws_both_locales_and_leaves_short_buffers_untouched() {
    let len = (WIDTH * HEIGHT) as usize;
    let mut english = vec![0; len];
    let mut chinese = vec![0; len];
    unsafe {
        assert!(!pl_client_stream_bar_draw(
            english.as_mut_ptr(),
            len - 1,
            false
        ));
        assert!(english.iter().all(|&pixel| pixel == 0));
        assert!(pl_client_stream_bar_draw(english.as_mut_ptr(), len, false));
        assert!(pl_client_stream_bar_draw(chinese.as_mut_ptr(), len, true));
    }
    assert_ne!(english, chinese);
    for pixels in [english, chinese] {
        assert!(pixels.iter().all(|pixel| pixel >> 24 == 0xff));
        assert_eq!(pixels[0], PLAN_B_BAR_EDGE);
        assert_eq!(pixels[(5 * WIDTH + BUTTONS[0].0) as usize], PLAN_B_ACCENT_GLACIER);
        assert_eq!(pixels[(5 * WIDTH + BUTTONS[1].0) as usize], PLAN_B_DANGER_RIM);
        assert_eq!(pixels[(8 * WIDTH + BUTTONS[1].0 + 4) as usize], PLAN_B_DANGER_BG);
        assert!(pixels.contains(&PLAN_B_TEXT_PRIMARY) || pixels.contains(&PLAN_B_ON_GLACIER));
    }
}

#[test]
fn waits_for_host_before_accepting_another_display_request() {
    let _guard = DISPLAY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    pl_client_stream_display_reset();
    pl_client_stream_display_queue(-999);
    assert_eq!(pl_client_stream_display_take(), 0);
    pl_client_stream_display_queue(-1920);
    pl_client_stream_display_queue(30);
    assert_eq!(pl_client_stream_display_take(), -1920);
    assert_eq!(pl_client_stream_display_take(), 0);
    pl_client_stream_display_finish(true);
    assert_eq!(pl_client_stream_display_status(), DISPLAY_APPLIED);
    pl_client_stream_display_queue(60);
    assert_eq!(pl_client_stream_display_take(), 60);
    pl_client_stream_display_finish(false);
    assert_eq!(pl_client_stream_display_status(), DISPLAY_FAILED);
}

#[test]
fn manages_live_bitrate_state_and_presets() {
    let _guard = DISPLAY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut presets = [0i32; 16];
    let count = unsafe { pl_client_stream_bitrate_presets(presets.as_mut_ptr(), presets.len()) };
    assert_eq!(count, BITRATES.len());
    assert_eq!(&presets[..count], &BITRATES);

    pl_client_stream_bitrate_reset(50_000, true, true, 20_000);
    let mut state = BitrateState::default();
    assert!(unsafe { pl_client_stream_bitrate_state(&mut state) });
    assert!(state.auto_active);
    assert_eq!(state.ceiling_kbps, 50_000);

    assert!(!pl_client_stream_bitrate_request(80_000));
    assert!(pl_client_stream_bitrate_request(-1));
    assert!(unsafe { pl_client_stream_bitrate_state(&mut state) });
    assert_eq!(state.requested_kbps, 50_000);
    assert!(!state.auto_active);

    pl_client_stream_bitrate_confirm(50_000, false, true);
    assert!(unsafe { pl_client_stream_bitrate_state(&mut state) });
    assert_eq!(state.applied_kbps, 50_000);
    assert_eq!(state.requested_kbps, 0);

    assert!(pl_client_stream_bitrate_request(15_000));
    pl_client_stream_bitrate_confirm(0, false, false);
    assert!(unsafe { pl_client_stream_bitrate_state(&mut state) });
    assert_eq!(state.requested_kbps, -1);

    assert!(pl_client_stream_bitrate_request(0));
    assert!(unsafe { pl_client_stream_bitrate_state(&mut state) });
    assert!(state.auto_active);
}

#[test]
fn manages_controls_mic_and_display_item_queries() {
    let _guard = DISPLAY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    pl_client_stream_controls_reset();
    let mut state = ControlState::default();
    assert!(unsafe { pl_client_stream_controls_get(&mut state) });
    assert!(state.chinese);
    assert!(state.local_cursor_available);
    assert!(!state.disconnect_requested);

    state.muted = true;
    state.stats = true;
    state.compact = true;
    state.fullscreen = true;
    state.local_cursor = true;
    unsafe { pl_client_stream_controls_set(&state) };

    let detail = b"Mic ready\0";
    unsafe { pl_client_stream_controls_set_mic(2, detail.as_ptr().cast()) };
    let mut buf = [0u8; 32];
    let detail_len =
        unsafe { pl_client_stream_controls_get_mic_detail(buf.as_mut_ptr().cast(), buf.len()) };
    assert_eq!(detail_len, 9);
    assert_eq!(&buf[..detail_len], b"Mic ready");

    pl_client_stream_controls_request_disconnect();
    let mut updated = ControlState::default();
    assert!(unsafe { pl_client_stream_controls_get(&mut updated) });
    assert!(updated.muted);
    assert!(updated.stats);
    assert!(updated.compact);
    assert!(updated.fullscreen);
    assert!(updated.local_cursor);
    assert_eq!(updated.mic_state, 2);
    assert!(updated.disconnect_requested);

    pl_client_stream_display_reset();
    let line = br#"{"command":"displayMenuSnapshot","data":"1000,1,1,446973706C6179;1001,2,0,313932307831303830","protocolVersion":1}"#;
    assert!(unsafe { pl_client_stream_display_menu_update(line.as_ptr(), line.len()) });
    assert_eq!(pl_client_stream_display_item_count(), 2);
    let mut token = 0;
    let mut desktop = false;
    let mut current = false;
    let mut title = [0u8; 32];
    assert!(unsafe {
        pl_client_stream_display_item_get(
            1,
            &mut token,
            &mut desktop,
            &mut current,
            title.as_mut_ptr().cast(),
            title.len(),
        )
    });
    assert_eq!(token, 1001);
    assert!(desktop);
    assert!(!current);
    assert_eq!(&title[..9], b"1920x1080");
    assert_eq!(pl_client_stream_display_status(), 0);
    assert_eq!(
        pl_client_stream_menu_action_from_id(COMPACT_MENU_ITEM),
        MenuAction {
            kind: TOGGLE_COMPACT,
            value: 0
        }
    );
    pl_client_stream_display_reset();
}

#[test]
fn tracks_pending_capture_target_across_take_until_finish_and_bumps_revision() {
    let _guard = DISPLAY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    pl_client_stream_display_reset();
    let rev0 = display_state_revision();
    let line = br#"{"command":"displayMenuSnapshot","data":"1000,1,1,312E20446973706C61792031;1001,1,0,322E20446973706C61792032;1002,2,1,313932307831303830","protocolVersion":1}"#;
    assert!(unsafe { pl_client_stream_display_menu_update(line.as_ptr(), line.len()) });
    let rev1 = display_state_revision();
    assert!(rev1 > rev0);

    let captures = capture_display_items();
    assert_eq!(captures.len(), 2);
    assert_eq!(captures[0].token, 1000);
    assert_eq!(captures[1].token, 1001);
    assert_eq!(pending_capture_target(), None);

    pl_client_stream_display_queue(1001);
    let rev2 = display_state_revision();
    assert!(rev2 > rev1);
    assert_eq!(pending_capture_target(), Some((Some(1), 1001)));

    // Taking the queued IPC request must keep pending_capture_target alive while awaiting host ack!
    assert_eq!(pl_client_stream_display_take(), 1001);
    assert_eq!(pending_capture_target(), Some((Some(1), 1001)));

    assert!(pl_client_stream_display_finish(true));
    assert_eq!(pending_capture_target(), None);
    assert!(display_state_revision() > rev2);
    pl_client_stream_display_reset();
}

#[test]
fn display_menu_refresh_failure_does_not_mark_display_failed_or_flash_toast() {
    let _guard = DISPLAY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    pl_client_stream_display_reset();
    pl_client_stream_display_queue(REFRESH_DISPLAY_MENU);
    assert_eq!(pl_client_stream_display_take(), REFRESH_DISPLAY_MENU);
    assert!(pl_client_stream_display_finish(false));
    assert_eq!(pl_client_stream_display_status(), 0);
    // Ensure viewport zoom menu item IDs map cleanly to SET_VIEWPORT_ZOOM.
    assert_eq!(
        pl_client_stream_menu_action_from_id(60),
        MenuAction {
            kind: crate::stream_bar::SET_VIEWPORT_ZOOM,
            value: 100
        }
    );
    assert_eq!(
        pl_client_stream_menu_action_from_id(63),
        MenuAction {
            kind: crate::stream_bar::SET_VIEWPORT_ZOOM,
            value: 200
        }
    );
    pl_client_stream_display_reset();
}
