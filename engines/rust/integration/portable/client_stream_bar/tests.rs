use super::display::{parse_display_items, DisplayItem, DISPLAY_STATUS};
use super::menu::menu_action;
use super::*;
use crate::windows_bridge_policy::display_menu_payload;
use std::sync::atomic::Ordering::Relaxed;

static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
        assert_eq!(pixels[(5 * WIDTH + BUTTONS[0].0) as usize], 0xff2a453f);
        assert_eq!(pixels[(5 * WIDTH + BUTTONS[1].0) as usize], 0xff623635);
        assert!(pixels.contains(&0xfff3fbf8));
    }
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
fn waits_for_host_before_accepting_another_display_request() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    pl_client_stream_display_reset();
    pl_client_stream_display_queue(-999);
    assert_eq!(pl_client_stream_display_take(), 0);
    pl_client_stream_display_queue(-1920);
    pl_client_stream_display_queue(30);
    assert_eq!(pl_client_stream_display_take(), -1920);
    assert_eq!(pl_client_stream_display_take(), 0);
    pl_client_stream_display_finish(true);
    assert_eq!(DISPLAY_STATUS.load(Relaxed), DISPLAY_APPLIED);
    pl_client_stream_display_queue(60);
    assert_eq!(pl_client_stream_display_take(), 60);
    pl_client_stream_display_finish(false);
    assert_eq!(DISPLAY_STATUS.load(Relaxed), DISPLAY_FAILED);
}

#[test]
fn manages_live_bitrate_state_and_presets() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
}
