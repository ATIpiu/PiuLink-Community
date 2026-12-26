use super::*;

#[test]
fn physical_key_distinguishes_modifier_sides_and_preserves_synthetic_codes() {
    assert_eq!(physical_virtual_key(VK_SHIFT as u8, 0x36 << 16), VK_RSHIFT as u8);
    assert_eq!(physical_virtual_key(VK_SHIFT as u8, 0x2a << 16), VK_LSHIFT as u8);
    assert_eq!(physical_virtual_key(VK_CONTROL as u8, 0x11d << 16), VK_RCONTROL as u8);
    assert_eq!(physical_virtual_key(VK_MENU as u8, 0x38 << 16), VK_LMENU as u8);
    assert_eq!(physical_virtual_key(VK_MENU as u8, 1), VK_MENU as u8);
}

#[test]
fn config_initial_hud_mode_prefers_tri_state_and_falls_back_to_legacy_bool() {
    let parse = |extra: serde_json::Value| {
        let mut base = serde_json::json!({
            "endpoint": "127.0.0.1",
            "rtspUrl": "rtspenc://127.0.0.1:48010",
            "riKey": ([0u8; 16]),
            "riKeyId": 0,
            "width": 16,
            "height": 8,
            "fps": 30,
            "codec": "H.264",
            "bitrateKbps": 6500,
            "audioChannels": 2,
            "displayMode": "windowed",
            "desktopMouseMode": true,
            "hdr": false,
        });
        if let (Some(base_obj), Some(extra_obj)) = (base.as_object_mut(), extra.as_object()) {
            for (key, value) in extra_obj {
                base_obj.insert(key.clone(), value.clone());
            }
        }
        serde_json::from_value::<Config>(base).unwrap().initial_hud_mode()
    };
    use piulink_client_app::HudMode;
    assert_eq!(parse(serde_json::json!({"hudMode": "detailed"})), HudMode::Detailed);
    assert_eq!(parse(serde_json::json!({"hudMode": "off", "showPerformanceOverlay": true})), HudMode::Off);
    assert_eq!(parse(serde_json::json!({"showPerformanceOverlay": true})), HudMode::Simple);
    assert_eq!(parse(serde_json::json!({"showPerformanceOverlay": false})), HudMode::Off);
}

#[test]
fn stream_panel_mouse_mode_actions_target_set_mouse_mode_instead_of_cursor_toggle() {
    use crate::stream_panel::{PanelItem, SET_MOUSE_MODE};
    let desktop = PanelItem::MouseDesktop.to_action();
    let locked = PanelItem::MouseLocked.to_action();
    assert_eq!((desktop.kind, desktop.value), (SET_MOUSE_MODE, 1));
    assert_eq!((locked.kind, locked.value), (SET_MOUSE_MODE, 0));
}

#[test]
fn legacy_mouse_mode_chord_runs_through_the_win32_player_window() {
    let config: Config = serde_json::from_value(serde_json::json!({
        "endpoint": "127.0.0.1",
        "rtspUrl": "rtspenc://127.0.0.1:48010",
        "riKey": ([0u8; 16]),
        "riKeyId": 0,
        "width": 16,
        "height": 8,
        "fps": 30,
        "codec": "H.264",
        "bitrateKbps": 6500,
        "audioChannels": 2,
        "displayMode": "windowed",
        "desktopMouseMode": true,
        "hdr": false,
    }))
    .unwrap();
    let (sender, received) = mpsc::channel();
    let state = new_state(&config, sender, KeyMappingTable::default(), false);
    state.controls.persist_hud_mode.store(false, Ordering::Relaxed);
    let window = TestWindow::new(&state);
    let mouse_move = || event(window.0, WM_MOUSEMOVE, 0, 70 << 16 | 100);

    chord(window.0, b'M');
    assert!(state.absolute.get());
    assert!(received.try_recv().is_err());
    state.playing.set(true);
    state.picture.lock().unwrap().replace(Arc::new(Picture {
        width: 16,
        height: 8,
        serial: 1,
        bytes: vec![128; 16 * 8 * 3 / 2],
        format: PictureFormat::Nv12,
        bitmap: OnceLock::new(),
        gpu_frame: None,
    }));
    mouse_move();
    assert!(matches!(received.try_recv(), Ok(Input::Position { .. })));
    state.buttons.borrow_mut().insert(1);
    state.controls.cursor_hidden.store(true, Ordering::Relaxed);
    let clip_before = clip();

    chord(window.0, b'M');
    assert!(!state.absolute.get());
    assert!(!state.controls.cursor_hidden.load(Ordering::Relaxed));
    assert!(
        !state.relative_mouse.active(),
        "A hidden window must not capture the pointer"
    );
    assert!(state.keys.borrow().is_empty());
    assert!(state.buttons.borrow().is_empty());
    let sent: Vec<_> = received.try_iter().collect();
    assert!(sent.iter().any(|event| matches!(
        event,
        Input::Button {
            button: 1,
            released: true
        }
    )));
    assert!(sent.iter().any(|event| matches!(
        event,
        Input::Extension {
            operation: 4,
            value: 0
        }
    )));
    assert!(sent
        .iter()
        .all(|event| !matches!(event, Input::Key { code: b'M', .. })));
    mouse_move();
    assert!(received.try_recv().is_err());
    state.mouse.set(Some((94, 72)));
    mouse_move();
    assert!(matches!(
        received.try_recv(),
        Ok(Input::Relative { x: 6, y: -2 })
    ));

    chord(window.0, b'M');
    assert!(state.absolute.get());
    assert!(state.mouse.get().is_none());
    assert_eq!(
        clip(),
        clip_before,
        "The hidden window changed desktop pointer confinement"
    );
    let back_to_abs: Vec<_> = received.try_iter().collect();
    assert!(back_to_abs.iter().any(|event| matches!(
        event,
        Input::Extension {
            operation: 4,
            value: 1
        }
    )));
    mouse_move();
    assert!(matches!(received.try_recv(), Ok(Input::Position { .. })));

    event(window.0, WM_KEYDOWN, b'M' as usize, 1);
    event(window.0, WM_KEYUP, b'M' as usize, 1);
    for released in [false, true] {
        assert!(matches!(received.try_recv(),
            Ok(Input::Key { code: b'M', released: actual, .. }) if actual == released));
    }
    assert!(state.absolute.get());
    assert!(!state.controls.hud_visible());
    chord(window.0, b'S');
    assert!(state.controls.hud_visible());
    assert_eq!(state.controls.hud_mode_value(), piulink_client_app::HudMode::Simple);
    chord(window.0, b'S');
    assert!(state.controls.hud_visible());
    assert_eq!(state.controls.hud_mode_value(), piulink_client_app::HudMode::Detailed);
    chord(window.0, b'S');
    assert!(!state.controls.hud_visible());
    assert_eq!(state.controls.hud_mode_value(), piulink_client_app::HudMode::Off);

    received.try_iter().for_each(drop);
    assert!(!state.pointer_lock_requested());
    chord(window.0, b'L');
    assert!(state.pointer_lock_requested());
    chord(window.0, b'M');
    assert!(!state.absolute.get());
    assert!(state.pointer_lock_requested());
    chord(window.0, b'M');
    assert!(state.absolute.get());
    assert!(state.pointer_lock_requested());
    chord(window.0, b'L');
    assert!(!state.pointer_lock_requested());
    assert_eq!(clip(), clip_before);
    assert!(received
        .try_iter()
        .all(|event| !matches!(event, Input::Key { code: b'L', .. })));

    local_clipboard::fixture("A鹊😀\r\nnext\r!");
    chord(window.0, b'V');
    let mut sent: Vec<_> = received.try_iter().collect();
    let Some(Input::Text(text)) = sent.pop() else {
        panic!("The explicit shortcut did not type the clipboard text")
    };
    assert_eq!(text.as_str(), "A鹊😀\nnext\r!");
    for code in [VK_CONTROL, VK_MENU, VK_SHIFT] {
        assert!(sent.iter().any(|event| matches!(event, Input::Key { code: found, released: true, .. } if *found == code as u8)));
    }
    assert!(sent
        .iter()
        .all(|event| !matches!(event, Input::Text(_) | Input::Key { code: b'V', .. })));

    event(window.0, WM_KEYDOWN, VK_CONTROL as usize, 1);
    event(window.0, WM_KEYDOWN, b'V' as usize, 1);
    event(window.0, WM_KEYUP, b'V' as usize, 1);
    event(window.0, WM_KEYUP, VK_CONTROL as usize, 1);
    let sent: Vec<_> = received.try_iter().collect();
    assert!(!sent.iter().any(|event| matches!(event, Input::Text(_))));
    for released in [false, true] {
        assert!(sent.iter().any(|event| matches!(event, Input::Key { code: b'V', released: found, .. } if *found == released)));
    }

    let mut limits = MINMAXINFO::default();
    event(
        window.0,
        WM_GETMINMAXINFO,
        0,
        (&mut limits as *mut MINMAXINFO) as isize,
    );
    assert_ne!(
        unsafe {
            SetWindowPos(
                window.0,
                null_mut(),
                0,
                0,
                limits.ptMinTrackSize.x + 50,
                limits.ptMinTrackSize.y + 50,
                SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER,
            )
        },
        0
    );
    let original_rect = window_rect(window.0);
    let previous_clip = clip();
    state.pointer_region_override.set(Some(true));
    chord(window.0, b'P');
    assert!(state.compact.get().is_some());
    assert!(!state.pointer_lock_requested());
    assert_ne!(
        unsafe { GetWindowLongPtrW(window.0, GWL_EXSTYLE) } & WS_EX_TOPMOST as isize,
        0
    );
    assert_ne!(window_rect(window.0), original_rect);
    assert_eq!(unsafe { IsWindowVisible(window.0) }, 0);
    assert_ne!(unsafe { GetForegroundWindow() }, window.0);
    assert_eq!(clip(), previous_clip);
    event(
        window.0,
        WM_GETMINMAXINFO,
        0,
        (&mut limits as *mut MINMAXINFO) as isize,
    );
    assert_eq!(limits.ptMinTrackSize.y, unsafe {
        CompactWindow::min_height(window.0)
    });

    chord(window.0, b'P');
    assert!(state.compact.get().is_none());
    assert!(state.pointer_lock_requested());
    assert_eq!(
        unsafe { GetWindowLongPtrW(window.0, GWL_EXSTYLE) } & WS_EX_TOPMOST as isize,
        0
    );
    assert_eq!(window_rect(window.0), original_rect);
    assert_eq!(unsafe { IsWindowVisible(window.0) }, 0);
    assert_eq!(clip(), previous_clip);
    assert!(received
        .try_iter()
        .all(|event| !matches!(event, Input::Key { code: b'P', .. })));
    state.pointer_region_override.set(None);

    chord(window.0, b'D');
    assert_ne!(unsafe { IsIconic(window.0) }, 0);
    assert_ne!(unsafe { GetForegroundWindow() }, window.0);
    chord(window.0, b'Q');
    let mut quit = MSG::default();
    assert_ne!(
        unsafe { PeekMessageW(&mut quit, window.0, WM_CLOSE, WM_CLOSE, PM_REMOVE) },
        0
    );
}

struct TestWindow(HWND);

impl TestWindow {
    fn new(state: &State) -> Self {
        static CLASS: OnceLock<()> = OnceLock::new();
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = wide("PiuLinkLocalKeyFixture");
            CLASS.get_or_init(|| {
                let registration = WNDCLASSW {
                    lpfnWndProc: Some(wndproc),
                    hInstance: instance,
                    lpszClassName: class.as_ptr(),
                    ..Default::default()
                };
                assert_ne!(RegisterClassW(&registration), 0);
            });
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                null(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                320,
                220,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            assert!(!window.is_null());
            SetWindowLongPtrW(window, GWLP_USERDATA, state as *const State as isize);
            assert_eq!(IsWindowVisible(window), 0);
            Self(window)
        }
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.0, GWLP_USERDATA, 0);
            DestroyWindow(self.0);
        }
    }
}

fn event(window: HWND, message: u32, key: usize, options: isize) {
    unsafe {
        SendMessageW(window, message, key, options);
    }
}

fn chord(window: HWND, key: u8) {
    for modifier in [VK_CONTROL, VK_MENU, VK_SHIFT] {
        event(window, WM_KEYDOWN, modifier as usize, 1);
    }
    event(window, WM_SYSKEYDOWN, key.into(), 1 | (1 << 29));
    event(window, WM_SYSKEYDOWN, key.into(), 1 | (1 << 29) | (1 << 30));
    for modifier in [VK_SHIFT, VK_MENU, VK_CONTROL] {
        event(window, WM_KEYUP, modifier as usize, 1);
    }
    event(window, WM_KEYUP, key.into(), 1);
}

fn clip() -> (i32, i32, i32, i32) {
    let mut rect = RECT::default();
    assert_ne!(unsafe { GetClipCursor(&mut rect) }, 0);
    (rect.left, rect.top, rect.right, rect.bottom)
}

fn window_rect(window: HWND) -> (i32, i32, i32, i32) {
    let mut rect = RECT::default();
    assert_ne!(unsafe { GetWindowRect(window, &mut rect) }, 0);
    (rect.left, rect.top, rect.right, rect.bottom)
}

#[test]
fn display_switch_hotkeys_and_title_tab_clicks_queue_display_tokens_without_hijacking_ctrl_digits() {
    use crate::stream_bar::{
        pl_client_stream_display_finish, pl_client_stream_display_reset,
        pl_client_stream_display_take, set_display_items_for_test, DisplayItem, DISPLAY_TEST_LOCK,
    };

    let _guard = DISPLAY_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    struct ResetOnDrop;
    impl Drop for ResetOnDrop {
        fn drop(&mut self) {
            pl_client_stream_display_reset();
        }
    }
    let _reset = ResetOnDrop;
    pl_client_stream_display_reset();

    set_display_items_for_test(vec![
        DisplayItem {
            token: 1000,
            desktop: false,
            current: true,
            title: "1. DELL U2723QE".to_owned(),
        },
        DisplayItem {
            token: 1001,
            desktop: false,
            current: false,
            title: "2. LG 27GP950".to_owned(),
        },
        DisplayItem {
            token: 1002,
            desktop: true,
            current: true,
            title: "2560 × 1440 · 120 Hz".to_owned(),
        },
    ]);

    let config: Config = serde_json::from_value(serde_json::json!({
        "endpoint": "127.0.0.1",
        "rtspUrl": "rtspenc://127.0.0.1:48010",
        "riKey": ([0u8; 16]),
        "riKeyId": 0,
        "width": 1280,
        "height": 720,
        "fps": 60,
        "codec": "H.264",
        "bitrateKbps": 15000,
        "audioChannels": 2,
        "displayMode": "windowed",
        "desktopMouseMode": true,
        "hdr": false,
    }))
    .unwrap();
    let (sender, received) = mpsc::channel();
    let mut state = new_state(&config, sender, KeyMappingTable::default(), true);
    Arc::get_mut(&mut state.controls).unwrap().live_display = true;
    state.playing.set(true);
    let window = TestWindow::new(&state);
    unsafe {
        SetWindowPos(
            window.0,
            null_mut(),
            0,
            0,
            1000,
            640,
            SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER,
        );
        state
            .chrome
            .replace(Some(std::rc::Rc::new(Chrome::new(window.0))));
    }

    // 1. Ordinary Ctrl+2 must NOT be hijacked — it must forward '2' to the remote desktop!
    event(window.0, WM_KEYDOWN, VK_CONTROL as usize, 1);
    event(window.0, WM_KEYDOWN, b'2' as usize, 1);
    event(window.0, WM_KEYUP, b'2' as usize, 1);
    event(window.0, WM_KEYUP, VK_CONTROL as usize, 1);
    let forwarded: Vec<_> = received.try_iter().collect();
    assert_eq!(pl_client_stream_display_take(), 0);
    assert!(forwarded
        .iter()
        .any(|ev| matches!(ev, Input::Key { code: b'2', released: false, .. })));

    // 2. Ctrl+Alt+Shift+2 switches directly to remote screen 2 (token 1001) without forwarding '2'!
    chord(window.0, b'2');
    assert_eq!(pl_client_stream_display_take(), 1001);
    assert!(received
        .try_iter()
        .all(|ev| !matches!(ev, Input::Key { code: b'2', .. })));
    pl_client_stream_display_finish(true);

    // 3. Ctrl+Alt+Shift+1 on already-current screen 1 does not enqueue a redundant switch.
    chord(window.0, b'1');
    assert_eq!(pl_client_stream_display_take(), 0);

    // 4. Ctrl+Alt+Shift+5 (out-of-range screen) does not enqueue a switch.
    chord(window.0, b'5');
    assert_eq!(pl_client_stream_display_take(), 0);

    // 5. Clicking screen 2's title-bar leaf tab triggers pl_client_stream_display_queue(1001)
    //    without leaking mouse button events to the remote host.
    let area = unsafe { client_area(window.0) };
    let tab2_bounds = {
        let chrome_ref = state.chrome.borrow();
        let chrome = chrome_ref.as_ref().unwrap();
        let captures = crate::stream_bar::capture_display_items();
        let tabs = chrome.title_tabs_layout(area, true, &captures, None);
        assert_eq!(tabs.slots.len(), 2);
        tabs.slots[1].bounds
    };
    let click_x = (tab2_bounds.left + tab2_bounds.right) / 2;
    let click_y = (tab2_bounds.top + tab2_bounds.bottom) / 2;
    let lparam = ((click_y as usize & 0xffff) << 16) | (click_x as usize & 0xffff);
    event(window.0, WM_LBUTTONDOWN, 1, lparam as isize);
    event(window.0, WM_LBUTTONUP, 0, lparam as isize);
    assert_eq!(pl_client_stream_display_take(), 1001);
    assert!(received
        .try_iter()
        .all(|ev| !matches!(ev, Input::Button { .. })));
    pl_client_stream_display_finish(true);
}

#[test]
fn borderless_window_toggle_strips_and_restores_frame_while_preserving_rect() {
    let config: Config = serde_json::from_value(serde_json::json!({
        "endpoint": "127.0.0.1",
        "rtspUrl": "rtspenc://127.0.0.1:48010",
        "riKey": ([0u8; 16]),
        "riKeyId": 0,
        "width": 1280,
        "height": 720,
        "fps": 60,
        "codec": "H.264",
        "bitrateKbps": 15000,
        "audioChannels": 2,
        "displayMode": "windowed",
        "desktopMouseMode": true,
        "hdr": false,
    }))
    .unwrap();
    let (sender, _received) = mpsc::channel();
    let state = new_state(&config, sender, KeyMappingTable::default(), false);
    state.playing.set(true);
    let window = TestWindow::new(&state);
    state
        .chrome
        .replace(Some(std::rc::Rc::new(unsafe { Chrome::new(window.0) })));
    unsafe {
        SetWindowPos(
            window.0,
            null_mut(),
            120,
            90,
            800,
            520,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }

    let before_rect = window_rect(window.0);
    assert_eq!(before_rect, (120, 90, 920, 610));
    let before_style = unsafe { GetWindowLongPtrW(window.0, GWL_STYLE) as u32 };
    assert_eq!(before_style & (WS_CAPTION | WS_THICKFRAME), WS_CAPTION | WS_THICKFRAME);
    assert!(!state.is_borderless_window());
    assert!(!state.is_frameless());

    // Toggle borderless ON: removes WS_CAPTION / WS_THICKFRAME while keeping exact window rect.
    unsafe { state.toggle_borderless_window(window.0) };
    assert!(state.is_borderless_window());
    assert!(state.is_frameless());
    assert!(state.windowed.get().is_none());
    let borderless_style = unsafe { GetWindowLongPtrW(window.0, GWL_STYLE) as u32 };
    assert_eq!(borderless_style & WS_CAPTION, 0);
    assert_eq!(borderless_style & WS_THICKFRAME, 0);
    assert_ne!(borderless_style & WS_POPUP, 0);
    assert_eq!(window_rect(window.0), before_rect);

    // Toggle borderless OFF: restores native frame while keeping exact window rect.
    unsafe { state.toggle_borderless_window(window.0) };
    assert!(!state.is_borderless_window());
    assert!(!state.is_frameless());
    let restored_style = unsafe { GetWindowLongPtrW(window.0, GWL_STYLE) as u32 };
    assert_eq!(restored_style & (WS_CAPTION | WS_THICKFRAME), WS_CAPTION | WS_THICKFRAME);
    assert_eq!(restored_style & WS_POPUP, 0);
    assert_eq!(window_rect(window.0), before_rect);
}

#[test]
fn key_mapping_remaps_ctrl_c_to_meta_c_and_preserves_physical_quit_hotkey() {
    use piulink_client_app::key_mapping::{
        MODIFIER_CTRL, MODIFIER_META, VK_CAPITAL, VK_LCONTROL, VK_LWIN,
    };

    let config: Config = serde_json::from_value(serde_json::json!({
        "endpoint": "127.0.0.1",
        "rtspUrl": "rtspenc://127.0.0.1:48010",
        "riKey": ([0u8; 16]),
        "riKeyId": 0,
        "width": 1280,
        "height": 720,
        "fps": 60,
        "codec": "H.264",
        "bitrateKbps": 15000,
        "audioChannels": 2,
        "displayMode": "windowed",
        "desktopMouseMode": true,
        "hdr": false,
    }))
    .unwrap();

    // Verify CLI --key-map parsing and PIULINK_KEY_MAP fallback precedence.
    assert_eq!(
        parse_key_map_from_args(["--key-map", "162=91,91=162"]).as_deref(),
        Some("162=91,91=162")
    );
    assert_eq!(
        parse_key_map_from_args(["--key-map=65=66,66=65"]).as_deref(),
        Some("65=66,66=65")
    );
    assert_eq!(
        config
            .resolve_key_map_spec(Some("162=91,91=162"), Some("65=66"))
            .as_deref(),
        Some("162=91,91=162")
    );
    assert_eq!(
        config.resolve_key_map_spec(None, Some("65=66")).as_deref(),
        Some("65=66")
    );

    // 1. Ctrl+C with 162=91,91=162 sends VK_LWIN + MODIFIER_META and 'C' + MODIFIER_META.
    let (sender, received) = mpsc::channel();
    let table = KeyMappingTable::from_spec("162=91,91=162,65=66,66=65,20=162");
    let state = new_state(&config, sender, table, false);
    state.playing.set(true);
    let window = TestWindow::new(&state);

    let lctrl_lparam = (0x1D << 16) as isize;
    let lalt_lparam = (0x38 << 16) as isize;
    let lshift_lparam = (0x2A << 16) as isize;

    event(window.0, WM_KEYDOWN, VK_CONTROL as usize, lctrl_lparam);
    event(window.0, WM_KEYDOWN, b'C' as usize, 1);
    event(window.0, WM_KEYUP, b'C' as usize, 1);
    event(window.0, WM_KEYUP, VK_CONTROL as usize, lctrl_lparam);

    let sent: Vec<_> = received.try_iter().collect();
    assert!(
        sent.iter().any(|ev| matches!(
            ev,
            Input::Key {
                code,
                released: false,
                modifiers,
                ..
            } if *code == VK_LWIN && (*modifiers & 0x0F) == MODIFIER_META
        )),
        "Expected physical LCtrl down to emit VK_LWIN + MODIFIER_META"
    );
    assert!(
        sent.iter().any(|ev| matches!(
            ev,
            Input::Key {
                code: b'C',
                released: false,
                modifiers,
                ..
            } if (*modifiers & 0x0F) == MODIFIER_META
        )),
        "Expected 'C' down while LCtrl held to emit 'C' + MODIFIER_META"
    );
    assert!(
        sent.iter().any(|ev| matches!(
            ev,
            Input::Key {
                code,
                released: true,
                modifiers,
                ..
            } if *code == VK_LWIN && (*modifiers & 0x0F) == 0
        )),
        "Expected physical LCtrl up to emit VK_LWIN up with modifiers=0"
    );

    // 2. Arbitrary key swap A <-> B and CapsLock -> Ctrl(L), plus focus-loss clean release.
    event(window.0, WM_KEYDOWN, b'A' as usize, 1);
    event(window.0, WM_KEYUP, b'A' as usize, 1);
    event(window.0, WM_KEYDOWN, b'B' as usize, 1);
    event(window.0, WM_KEYUP, b'B' as usize, 1);
    let swap_events: Vec<_> = received.try_iter().collect();
    assert!(swap_events.iter().any(|ev| matches!(
        ev,
        Input::Key { code: b'B', released: false, .. }
    )));
    assert!(swap_events.iter().any(|ev| matches!(
        ev,
        Input::Key { code: b'A', released: false, .. }
    )));

    event(window.0, WM_KEYDOWN, VK_CAPITAL as usize, 1);
    event(window.0, WM_KEYDOWN, b'K' as usize, 1);
    // Simulate focus loss while CapsLock (remapped to LCtrl) and 'K' are held.
    event(window.0, WM_KILLFOCUS, 0, 0);
    let caps_events: Vec<_> = received.try_iter().collect();
    assert!(caps_events.iter().any(|ev| matches!(
        ev,
        Input::Key {
            code,
            released: false,
            modifiers,
            ..
        } if *code == VK_LCONTROL && (*modifiers & 0x0F) == MODIFIER_CTRL
    )));
    assert!(caps_events.iter().any(|ev| matches!(
        ev,
        Input::Key {
            code: b'K',
            released: false,
            modifiers,
            ..
        } if (*modifiers & 0x0F) == MODIFIER_CTRL
    )));
    assert!(caps_events.iter().any(|ev| matches!(
        ev,
        Input::Key {
            code,
            released: true,
            ..
        } if *code == VK_LCONTROL
    )));

    // 3. Physical Ctrl+Alt+Shift+Q still triggers local WM_CLOSE even with LCtrl<->LWin remapping active!
    event(window.0, WM_KEYDOWN, VK_CONTROL as usize, lctrl_lparam);
    event(window.0, WM_KEYDOWN, VK_MENU as usize, lalt_lparam);
    event(window.0, WM_KEYDOWN, VK_SHIFT as usize, lshift_lparam);
    event(window.0, WM_SYSKEYDOWN, b'Q' as usize, 1 | (1 << 29));
    let mut quit = MSG::default();
    assert_ne!(
        unsafe { PeekMessageW(&mut quit, window.0, WM_CLOSE, WM_CLOSE, PM_REMOVE) },
        0,
        "Physical Ctrl+Alt+Shift+Q must still trigger WM_CLOSE when Ctrl<->Win is remapped"
    );
    assert!(
        received
            .try_iter()
            .all(|ev| !matches!(ev, Input::Key { code: b'Q', .. })),
        "Physical Ctrl+Alt+Shift+Q must not leak 'Q' to remote host"
    );
}
