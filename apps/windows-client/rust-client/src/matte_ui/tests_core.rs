use super::*;
use super::tests_helpers::*;

#[test]
#[ignore = "requires a read-only saved device fixture with local and same-name P2P profiles"]
fn saved_device_cards_distinguish_local_and_invitation_labels() {
    let path = std::env::var_os("PIULINK_TEST_HOSTS_JSON").unwrap();
    let data = std::fs::read(path).unwrap();
    let profiles: Vec<Device> = serde_json::from_slice(
        data.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&data)
    ).unwrap();
    let local = std::env::var("COMPUTERNAME").unwrap();
    let mut labels = std::collections::HashSet::new();
    let mut count = 0;
    for profile in &profiles {
        let alias = p2p_card_alias(profile, &local);
        if profile.custom_name || !profile.name.trim().eq_ignore_ascii_case(&local) {
            assert!(alias.is_none());
            continue;
        }
        if crate::devices::routes::is_p2p_loopback_address(&profile.address) {
            assert!(labels.insert(alias.unwrap()));
        } else {
            assert!(alias.is_none());
            count += 1;
        }
    }
    assert!(count > 0 && !labels.is_empty());
    eprintln!("profiles={} local={} unique_p2p_labels={}", profiles.len(), count, labels.len());
}

#[test]
fn p2p_card_names_are_stable_and_preserve_explicit_labels() {
    let mut d = Device {
        name: "Local-PC".into(), address: "127.22.1.10:48989".into(),
        id: Some(uuid::Uuid::new_v4().to_string()), ..Default::default()
    };
    let alias = p2p_card_alias(&d, "LOCAL-PC").unwrap();
    d.address = "127.99.4.88".into();
    assert_eq!(p2p_card_alias(&d, "Local-PC").unwrap(), alias);
    assert!(p2p_card_alias(&d, "other").is_none());
    d.custom_name = true;
    assert!(p2p_card_alias(&d, "Local-PC").is_none());
    d.custom_name = false;
    d.address = "192.168.1.10".into();
    assert!(p2p_card_alias(&d, "Local-PC").is_none());
}

#[test]
fn cached_tunnel_addresses_never_probe_the_local_host() {
    for address in ["127.32.1.99:48989", "[::ffff:127.2.3.4]:48989", "localhost:48989", "[::1]", "0.0.0.0"] {
        assert!(loopback_probe(address), "{address}");
    }
    for address in ["192.168.100.8:48989", "server.local", "[fd00::1]:48989"] {
        assert!(!loopback_probe(address), "{address}");
    }
}

    #[test]
    fn every_home_state_modal_tab_and_scope_renders_without_panic() {
        // 1. Empty Home + Footer
        let (tx, _rx) = tokio_mpsc::unbounded_channel();
        let empty = MatteUiState::new(PathBuf::from("PiuLink.Client.Rust.exe"), tx, false);
        render_harness(empty, false, false);

        // 2. Populated Home + ContextMenu + connecting & error states
        let (mut s, _rx) = populated_state();
        s.connecting = true;
        s.busy = true;
        s.progress = 0.6;
        s.connection_text = "正在握手…".to_string();
        s.error = "连接超时".to_string();
        s.menu_open = true;
        render_harness(s, true, false);

        // 3. Every ModalKind variant
        let pid = Uuid::new_v4();
        let all_modals: Vec<ModalKind> = vec![
            ModalKind::None,
            ModalKind::NewConnection,
            ModalKind::Discovered,
            ModalKind::HistoryRoutes {
                profile_filter: Some(pid),
                retry_reason: Some("原配对证书已失效".to_string()),
            },
            ModalKind::DeviceRoutes,
            ModalKind::EditDevice,
            ModalKind::UnlockCredential,
            ModalKind::Apps,
            ModalKind::Displays,
            ModalKind::Ssh,
            ModalKind::Transfer,
            ModalKind::About,
            ModalKind::RemoveDeviceConfirm,
            ModalKind::HostInviteQr,
        ];
        for modal in all_modals {
            let (mut s, _rx) = populated_state();
            s.modal = modal;
            render_harness(s, false, true);
        }

        // 4. NewConnection Manual tab with Advanced open
        let (mut s, _rx) = populated_state();
        s.modal = ModalKind::NewConnection;
        s.new_conn_tab = NewConnTab::Manual;
        s.new_advanced_open = true;
        render_harness(s, false, true);

        // 5. AuthPrompt across all 4 prompt kinds
        for kind in ["authorize", "compare", "streamReplace", "reconfigure"] {
            let (mut s, _rx) = populated_state();
            let (reply_tx, _reply_rx) = std_mpsc::channel();
            s.pending_prompt = Some(PendingPrompt {
                serial: s.connect_serial,
                prompt: Prompt {
                    clipboard_privacy_filter: None,
                    id: 1,
                    kind: kind.to_string(),
                    host: "工作站 A".to_string(),
                    fingerprint: "ABCDEF0123456789ABCDEF0123456789".to_string(),
                    status: "PasswordRejected".to_string(),
                    sequence: None,
                    text: None,
                },
                reply: Some(reply_tx),
                password_input: Zeroizing::new("secret".to_string()),
                remember_password: false,
            });
            s.modal = ModalKind::AuthPrompt;
            render_harness(s, false, true);
        }

        // 6. Apps modal across All / Recent / Favorites + search filter
        for filter in [AppFilter::All, AppFilter::Recent, AppFilter::Favorites] {
            let (mut s, _rx) = populated_state();
            s.modal = ModalKind::Apps;
            s.app_filter = filter;
            s.app_search = "desk".to_string();
            render_harness(s, false, true);
        }

        // 7. Settings -> Client across ALL 6 SettingsTab variants (including V6.6 Input tab)
        for tab in [
            SettingsTab::Stream,
            SettingsTab::Input,
            SettingsTab::Appearance,
            SettingsTab::Diagnostics,
            SettingsTab::Updates,
            SettingsTab::Community,
        ] {
            let (mut s, _rx) = populated_state();
            s.modal = ModalKind::Settings;
            s.settings_scope = SettingsScope::Client;
            s.settings_tab = tab;
            s.custom_port_enabled = true;
            s.diag_confirm_open = true;
            s.diag_preview = "{\"scope\":\"app-only\"}".to_string();
            s.update_status = "当前已是最新版本。".to_string();
            render_harness(s, false, true);
        }

        // 8. Settings -> Host across ALL 5 HostSettingsTab variants
        for host_tab in [
            HostSettingsTab::Security,
            HostSettingsTab::VideoEncoder,
            HostSettingsTab::DisplayRuntime,
            HostSettingsTab::Network,
            HostSettingsTab::FilesService,
        ] {
            let (mut s, _rx) = populated_state();
            s.modal = ModalKind::Settings;
            s.settings_scope = SettingsScope::Host;
            s.host_tab = host_tab;
            s.host_port_custom_enabled = true;
            s.local_host_error = "示例错误".to_string();
            render_harness(s, false, true);
        }
    }

    #[test]
    fn helpers_and_state_reducers_preserve_security_and_behavior_invariants() {
        // Device naming & endpoint combination
        assert_eq!(derive_device_name("  客厅  ", "192.168.1.5"), "客厅");
        assert_eq!(
            derive_device_name("", "https://atipiu.org:8443/piulink/join#abc"),
            "新电脑"
        );
        assert_eq!(derive_device_name("", "192.168.1.5:47989"), "192.168.1.5");

        assert_eq!(combine_host_and_port("192.168.1.5", "48000"), "192.168.1.5:48000");
        assert_eq!(combine_host_and_port("192.168.1.5:47989", "48000"), "192.168.1.5:47989");
        assert_eq!(combine_host_and_port("::1", "48000"), "[::1]:48000");
        assert_eq!(combine_host_and_port("[::1]", "48000"), "[::1]:48000");
        assert_eq!(combine_host_and_port("[::1]:47989", "48000"), "[::1]:47989");
        assert_eq!(
            combine_host_and_port("https://example.com/join#x", "48000"),
            "https://example.com/join#x"
        );

        // Video codecs mask
        assert_eq!(available_video_codecs(None), vec!["auto", "H.264", "HEVC", "AV1"]);
        assert_eq!(available_video_codecs(Some(0)), vec!["auto", "H.264"]);
        assert_eq!(available_video_codecs(Some(0x0100)), vec!["auto", "H.264", "HEVC"]);
        assert_eq!(available_video_codecs(Some(0x010000)), vec!["auto", "H.264", "AV1"]);

        // App classification & monogram
        assert!(classify_app("Desktop") == AppCategory::Desktop);
        assert!(classify_app("远程桌面") == AppCategory::Desktop);
        assert!(classify_app("Steam") == AppCategory::Game);
        assert!(classify_app("VS Code Studio") == AppCategory::Tool);
        assert!(classify_app("Blender") == AppCategory::Other);
        assert_eq!(app_monogram("blender"), "B");
        assert_eq!(app_monogram("  "), "A");

        // Prompt status text coverage
        for status in [
            "PasswordRejected",
            "ApprovalTimedOut",
            "ApprovalInterrupted",
            "Declined",
            "Unknown",
        ] {
            assert!(!prompt_status_text(status).is_empty());
        }

        // QR SVG generation
        let svg = qr_svg_markup_sized("https://atipiu.org:8443/piulink/join#test", 180)
            .expect("qr svg");
        assert!(svg.starts_with("<svg "));
        assert!(svg.contains("width=\"180\""));
        assert!(svg.contains("<rect"));

        // MatteUiState reducers: clear_host_passwords zeroes ALL password fields
        let (mut s, _rx) = populated_state();
        s.host_new_pwd_input = "NewSecret123".to_string();
        s.host_action_pwd_input = "ActionSecret123".to_string();
        s.edit_unlock_input = "Pin9988".to_string();
        clear_host_passwords(&mut s);
        assert!(s.host_new_pwd_input.is_empty());
        assert!(s.host_action_pwd_input.is_empty());
        assert!(s.edit_unlock_input.is_empty());

        // SSH device switching & disconnect
        assert!(s.open_ssh_device("dev-1"));
        assert_eq!(s.modal, ModalKind::Ssh);
        assert!(!s.open_ssh_device("dev-1"));
        s.ssh_connected = true;
        s.disconnect_ssh();
        assert!(!s.ssh_connected);
        assert!(!s.ssh_connecting);

        // Receiver lifecycle
        let req1 = s.begin_receiver("工作站 A");
        assert!(s.is_current_receiver(&req1));
        let req2 = s.begin_receiver("客厅主机");
        assert!(req1.load(Ordering::Acquire));
        assert!(!s.is_current_receiver(&req1));
        assert!(s.is_current_receiver(&req2));
        s.stop_receiver();
        assert!(req2.load(Ordering::Acquire));

        // Cancel active work
        let cancel = Arc::new(AtomicBool::new(false));
        s.active_cancel = Some(cancel.clone());
        s.busy = true;
        s.connecting = true;
        s.progress = 0.5;
        s.cancel_active_work();
        assert!(cancel.load(Ordering::Acquire));
        assert!(!s.busy);
        assert!(!s.connecting);
        assert_eq!(s.progress, 0.0);
    }


    #[test]
    fn canonical_motion_tokens_keyframes_and_virtualdom_classes_match_1_to_1() {
        // 1. Full stylesheet contains every canonical motion token, keyframe & utility class
        let css = &*FULL_MATTE_CSS;
        for token in crate::matte_theme::MOTION_TOKEN_NAMES {
            assert!(css.contains(token), "missing motion token in Windows CSS: {token}");
        }
        for kf in crate::matte_theme::KEYFRAME_NAMES {
            assert!(
                css.contains(&format!("@keyframes {kf}")),
                "missing motion keyframe in Windows CSS: {kf}"
            );
        }
        for cls in crate::matte_theme::MOTION_CLASS_NAMES {
            assert!(
                css.contains(&format!(".{cls}")),
                "missing motion class in Windows CSS: .{cls}"
            );
        }

        // 2. Forward page transition: Home -> Settings (Client tabs, rendered in-window — NEVER popup modal)
        let (mut s, _rx) = populated_state();
        s.navigate_to_modal(ModalKind::Settings);
        s.set_settings_scope(SettingsScope::Client);
        assert_eq!(s.nav_dir, NavDirection::Forward);
        assert_eq!(s.active_modal_motion_class(), "pl-page-forward");
        s.set_settings_tab(SettingsTab::Appearance);
        let dom = render_and_collect_classes(s, false, true);
        assert!(!dom.has_class("pl-modal-backdrop"), "Settings must NOT render as an overlay popup modal");
        assert!(dom.has_class("pl-page-forward"), "missing pl-page-forward on Settings");
        assert!(dom.has_class("pl-tab-panel"), "missing pl-tab-panel on Settings tab");

        // 3. Settings Host scope & live status dot pulse
        let (mut s, _rx) = populated_state();
        s.navigate_to_modal(ModalKind::Settings);
        s.set_settings_scope(SettingsScope::Host);
        s.set_host_tab(HostSettingsTab::Network);
        let dom = render_and_collect_classes(s, false, true);
        assert!(dom.has_class("pl-tab-panel"), "missing pl-tab-panel on Host tab");
        assert!(dom.has_class("pl-status-dot-live"), "missing pl-status-dot-live on ready host");

        // 4. Back navigation: Settings -> Home applies pl-page-back on #p-home
        let (mut s, _rx) = populated_state();
        s.navigate_to_modal(ModalKind::Apps);
        assert_eq!(s.active_modal_motion_class(), "pl-page-forward");
        s.navigate_back_home();
        assert_eq!(s.nav_dir, NavDirection::Back);
        assert_eq!(s.home_page_class(), "pl-page-back");
        let dom = render_and_collect_classes(s, false, false);
        assert!(dom.has_class("pl-page-back"), "missing pl-page-back when returning Home");

        // 5. Dialog modal spring class (NewConnection / About / HostInviteQr / Edit / Unlock / Remove / AuthPrompt)
        for dialog in [
            ModalKind::NewConnection,
            ModalKind::About,
            ModalKind::HostInviteQr,
            ModalKind::EditDevice,
            ModalKind::UnlockCredential,
            ModalKind::RemoveDeviceConfirm,
        ] {
            let (mut s, _rx) = populated_state();
            s.navigate_to_modal(dialog);
            assert_eq!(s.active_modal_motion_class(), "pl-modal-card");
            let dom = render_and_collect_classes(s, false, true);
            assert!(dom.has_class("pl-modal-backdrop"));
            assert!(dom.has_class("pl-modal-card"));
        }

        // 6. Popover (ContextMenu) + Toast + Reduced Motion root override
        let (mut s, _rx) = populated_state();
        s.menu_open = true;
        s.toast = "已复制".to_string();
        s.toast_visible = true;
        s.reduced_motion = true;
        assert!(s.root_classes().contains("pl-reduced-motion"));
        assert!(s.root_classes().contains("p-reduced-motion"));
        let dom = render_and_collect_classes(s, true, false);
        assert!(dom.has_class("pl-popover"), "missing pl-popover on ContextMenu");
        assert!(dom.has_class("pl-toast"), "missing pl-toast on visible toast");
        assert!(dom.has_class("pl-reduced-motion"), "missing pl-reduced-motion on root");
    }

    #[test]
    fn concurrent_multi_host_streams_coexist_and_close_independently() {
        let (mut s, _rx) = populated_state();
        let host_a = s.devices[0].target().to_owned();
        let host_b = s.devices[1].target().to_owned();

        let ctrl_a = Arc::new(ReconfigureControl::default());
        let run_a = Arc::new(AtomicBool::new(true));
        let cancel_a = Arc::new(AtomicBool::new(false));
        ctrl_a.set_ready(true);
        s.live_streams.push(ConcurrentStream {
            serial: 1,
            dest: ActiveStreamTarget {
                target: host_a.clone(),
                app: Application { id: Some(1), name: "Desktop".to_string() },
                privacy: false,
                route_id: None,
            },
            running: run_a.clone(),
            cancel: cancel_a,
            reconfigure: ctrl_a.clone(),
        });

        let ctrl_b = Arc::new(ReconfigureControl::default());
        let run_b = Arc::new(AtomicBool::new(true));
        let cancel_b = Arc::new(AtomicBool::new(false));
        ctrl_b.set_ready(true);
        s.live_streams.push(ConcurrentStream {
            serial: 2,
            dest: ActiveStreamTarget {
                target: host_b.clone(),
                app: Application { id: Some(1), name: "Desktop".to_string() },
                privacy: false,
                route_id: None,
            },
            running: run_b.clone(),
            cancel: cancel_b,
            reconfigure: ctrl_b.clone(),
        });

        assert!(s.is_target_streaming(&host_a));
        assert!(s.is_target_streaming(&host_b));
        s.selected_id = host_a.clone();
        assert!(s.can_reconfigure_active_stream());
        s.selected_id = host_b.clone();
        assert!(s.can_reconfigure_active_stream());

        // Closing host A leaves host B streaming undisturbed.
        run_a.store(false, Ordering::Release);
        s.live_streams.retain(|e| e.serial != 1);
        assert!(!s.is_target_streaming(&host_a));
        assert!(s.is_target_streaming(&host_b));
        assert!(s.can_reconfigure_active_stream());
    }

    #[test]
    fn active_stream_reconfigure_flow_saves_stops_and_restarts_once() {
        let (mut s, _rx) = populated_state();
        let active_id = s.selected_id.clone();
        let other_id = s.devices[1].target().to_owned();
        let control = Arc::new(ReconfigureControl::default());
        let cancel = Arc::new(AtomicBool::new(false));
        let dest = ActiveStreamTarget {
            target: active_id.clone(),
            app: Application {
                id: Some(1),
                name: "Desktop".to_string(),
            },
            privacy: false,
            route_id: None,
        };
        s.active_cancel = Some(cancel.clone());
        s.active_reconfigure = Some(control.clone());
        s.active_stream_dest = Some(dest.clone());
        s.busy = true;
        s.connecting = true;

        // Before first frame, reconfigure is not yet ready.
        assert!(s.is_streaming_selected_device());
        assert!(!s.can_reconfigure_active_stream());
        assert!(s.begin_reconfigure_save().is_none());

        // Publish rich displays and mark stream ready.
        control.publish_displays(vec![Display {
            device_id: "vdd_live".to_string(),
            name: "Live Virtual".to_string(),
            is_virtual: true,
            supports_window_gathering: Some(true),
            supports_display_scaling: Some(true),
            ..Display::default()
        }]);
        control.set_ready(true);
        assert!(s.can_reconfigure_active_stream());
        assert!(s.sync_active_stream_displays());
        assert_eq!(s.displays_for_selected()[0].device_id, "vdd_live");

        // Switching to another device prevents reconfiguring the streaming host.
        s.selected_id = other_id.clone();
        assert!(!s.is_streaming_selected_device());
        assert!(!s.can_reconfigure_active_stream());
        s.selected_id = active_id.clone();
        assert!(s.can_reconfigure_active_stream());

        // Trigger reconfigure save with updated settings.
        s.draft_settings.resolution = "2560x1440".to_string();
        s.draft_settings.frames_per_second = 120;
        s.draft_display = Some("vdd_live".to_string());
        let (target, settings, display, _save_cancel) =
            s.begin_reconfigure_save().expect("should begin reconfigure save");
        assert_eq!(target, active_id);
        assert_eq!(settings.resolution, "2560x1440");
        assert_eq!(settings.frames_per_second, 120);
        assert_eq!(display.as_deref(), Some("vdd_live"));
        assert!(!s.can_reconfigure_active_stream());

        // Complete Configure reply -> requests stream stop and transitions to Stopping.
        let mut updated = s.devices[0].clone();
        updated.stream_settings = Some(settings.clone());
        updated.display_id = display.clone();
        let notice = s.finish_reconfigure_save(Ok(Reply::Configured(updated)));
        assert!(notice.contains("正在关闭当前串流"), "unexpected notice: {notice}");
        assert!(control.is_requested());

        // Stream finishes with StreamReadyToReconfigure -> consumes restart once with peer app_id.
        let peer = RecoveryPeer::for_window_test();
        let (restart_dest, restart_settings, restart_display) = s
            .take_pending_reconfigure_restart(Some(dest.clone()), &peer, false)
            .expect("should restart stream with updated settings");
        assert_eq!(restart_dest.target, active_id);
        assert_eq!(restart_dest.app.id, Some(7));
        assert_eq!(restart_settings.resolution, "2560x1440");
        assert_eq!(restart_settings.frames_per_second, 120);
        assert_eq!(restart_display.as_deref(), Some("vdd_live"));
        assert!(s
            .take_pending_reconfigure_restart(Some(dest.clone()), &peer, false)
            .is_none());

        // Cancellation or device switch must prevent restart.
        s.pending_reconfigure = Some(PendingReconfigure::Stopping {
            target: active_id.clone(),
            settings: settings.clone(),
            display: display.clone(),
            privacy: false,
        });
        assert!(s
            .take_pending_reconfigure_restart(Some(dest.clone()), &peer, true)
            .is_none());
        s.pending_reconfigure = Some(PendingReconfigure::Stopping {
            target: active_id,
            settings,
            display,
            privacy: false,
        });
        s.selected_id = other_id;
        assert!(s
            .take_pending_reconfigure_restart(Some(dest), &peer, false)
            .is_none());

        // VirtualDom renders Settings modal cleanly while active stream is ready to reconfigure.
        let (mut render_state, _rx2) = populated_state();
        let ready_ctrl = Arc::new(ReconfigureControl::default());
        ready_ctrl.set_ready(true);
        render_state.active_reconfigure = Some(ready_ctrl);
        render_state.active_stream_dest = Some(ActiveStreamTarget {
            target: render_state.selected_id.clone(),
            app: Application {
                id: Some(1),
                name: "Desktop".to_string(),
            },
            privacy: false,
            route_id: None,
        });
        render_state.busy = true;
        render_state.connecting = true;
        render_state.navigate_to_modal(ModalKind::Settings);
        let dom = render_and_collect_classes(render_state, false, true);
        assert!(dom.has_class("p-banner"));
    }

    #[test]
    fn display_capabilities_filter_modes_scales_and_preserve_custom_values() {
        use crate::commands::DisplayMode;

        let physical = Display {
            device_id: "phys-1".to_string(),
            name: "Dell 4K".to_string(),
            is_primary: true,
            is_virtual: false,
            width: Some(3840),
            height: Some(2160),
            modes: vec![
                DisplayMode { width: 1920, height: 1080, fps: 60 },
                DisplayMode { width: 3840, height: 2160, fps: 60 },
                DisplayMode { width: 3840, height: 2160, fps: 120 },
            ],
            scale_percent: Some(150),
            scale_options: vec![100, 150, 200],
            supports_window_gathering: Some(true),
            supports_display_scaling: Some(true),
            ..Display::default()
        };
        let virtual_disp = Display {
            device_id: "vdd-0".to_string(),
            name: "PiuLink Virtual".to_string(),
            is_primary: false,
            is_virtual: true,
            supports_exclusive_capture: Some(true),
            width: Some(2560),
            height: Some(1440),
            modes: vec![
                DisplayMode { width: 1920, height: 1080, fps: 60 },
                DisplayMode { width: 2560, height: 1440, fps: 90 },
                DisplayMode { width: 2560, height: 1440, fps: 144 },
            ],
            scale_options: vec![100, 125, 175],
            supports_window_gathering: Some(true),
            supports_display_scaling: Some(true),
            ..Display::default()
        };
        let displays = vec![physical.clone(), virtual_disp.clone()];

        // 1. Physical display with supported resolution + custom preferred FPS (75) preserved!
        let caps = resolve_display_capabilities(&displays, None, false, "3840x2160", 75, 150);
        assert_eq!(caps.active_display.as_ref().unwrap().device_id, "phys-1");
        assert_eq!(caps.resolutions, vec!["1920x1080", "3840x2160"]);
        assert_eq!(caps.fps_options, vec![60, 75, 120]);
        assert_eq!(caps.scale_options, vec![0, 100, 150, 200]);
        assert!(caps.supports_display_scaling);
        assert!(caps.supports_window_gathering);

        // 2. Virtual display selected -> respects virtual modes & scale options, disables gather_windows.
        let v_caps = resolve_display_capabilities(
            &displays,
            Some("vdd-0"),
            false,
            "2560x1440",
            144,
            135,
        );
        assert_eq!(v_caps.active_display.as_ref().unwrap().device_id, "vdd-0");
        assert_eq!(v_caps.resolutions, vec!["1920x1080", "2560x1440"]);
        assert_eq!(v_caps.fps_options, vec![90, 144]);
        assert_eq!(v_caps.scale_options, vec![0, 100, 125, 135, 175]);
        assert!(v_caps.supports_display_scaling);
        assert!(!v_caps.supports_window_gathering);
        assert!(v_caps.window_gathering_note.is_some());

        // 3. Privacy mode selects exclusive virtual display and preserves custom saved resolution + FPS.
        let p_caps = resolve_display_capabilities(&displays, None, true, "2048x1152", 165, 0);
        assert_eq!(p_caps.active_display.as_ref().unwrap().device_id, "vdd-0");
        assert!(p_caps.resolutions.contains(&"2048x1152".to_string()));
        assert!(p_caps.fps_options.contains(&165));
        assert!(!p_caps.supports_window_gathering);

        // 4. Legacy host reporting supports_display_scaling=false & supports_window_gathering=false.
        let legacy_host_display = Display {
            supports_window_gathering: Some(false),
            supports_display_scaling: Some(false),
            ..physical
        };
        let l_caps = resolve_display_capabilities(
            &[legacy_host_display],
            None,
            false,
            "1920x1080",
            60,
            125,
        );
        assert!(!l_caps.supports_display_scaling);
        assert!(l_caps.display_scaling_note.is_some());
        assert!(!l_caps.supports_window_gathering);
        assert!(l_caps.window_gathering_note.is_some());
        assert!(l_caps.scale_options.contains(&125));
    }

    #[test]
    fn host_advertised_scale_options_are_filtered_to_supported_scales() {
        let display = Display {
            device_id: "phys-1".to_string(),
            name: "Monitor".to_string(),
            is_primary: true,
            is_virtual: false,
            width: Some(3840),
            height: Some(2160),
            modes: vec![],
            scale_percent: Some(150),
            // 110, 140, 425 are outside StreamExtras::SCALES
            scale_options: vec![100, 110, 125, 140, 150, 350, 400, 425],
            supports_window_gathering: Some(true),
            supports_display_scaling: Some(true),
            supports_exclusive_capture: None,
        };
        let caps = resolve_display_capabilities(&[display], None, false, "1920x1080", 60, 0);
        assert_eq!(caps.scale_options, vec![0, 100, 125, 150, 350, 400]);
        for &opt in &caps.scale_options {
            assert!(crate::profile_settings::StreamExtras::SCALES.contains(&opt));
        }
    }

    #[test]
    fn display_modal_inherits_global_default_settings_when_device_has_none() {
        let mut custom_global = StreamSettings::default();
        custom_global.resolution = "2560x1440".to_string();
        custom_global.frames_per_second = 120;
        let device_without_settings: Device = serde_json::from_str(
            r#"{"id":"f2f1ef35-f9bf-4d2d-a1d5-0945b967c448","name":"PC","address":"192.168.1.5"}"#,
        )
        .unwrap();
        let resolved =
            resolve_display_modal_settings(Some(&device_without_settings), || custom_global.clone());
        assert_eq!(resolved.resolution, "2560x1440");
        assert_eq!(resolved.frames_per_second, 120);
    }

    #[test]
    fn active_stream_reconfigure_updates_privacy_from_new_selection() {
        let (tx, _rx) = tokio_mpsc::unbounded_channel();
        let mut state = MatteUiState::new(PathBuf::new(), tx, false);
        let dev_id = "f2f1ef35-f9bf-4d2d-a1d5-0945b967c448".to_string();
        let device: Device = serde_json::from_str(&format!(
            r#"{{"id":"{dev_id}","name":"PC","address":"192.168.1.5","streamSettings":{{"resolution":"1920x1080","framesPerSecond":60}}}}"#
        ))
        .unwrap();
        state.devices = vec![device.clone()];
        state.selected_id = dev_id.clone();

        let reconfigure = Arc::new(ReconfigureControl::default());
        reconfigure.set_ready(true);
        state.active_reconfigure = Some(reconfigure);
        state.active_stream_dest = Some(ActiveStreamTarget {
            target: dev_id.clone(),
            app: Application {
                id: Some(1),
                name: "Desktop".to_string(),
            },
            privacy: true,
            route_id: None,
        });

        // Case 1: Was in Privacy Mode (true), user picks physical display -> privacy_target cleared -> restarts with privacy=false.
        state.privacy_target = None;
        state.draft_display = Some("phys-1".to_string());
        assert!(state.begin_reconfigure_save().is_some());
        let mut configured = device.clone();
        configured.display_id = Some("phys-1".to_string());
        let _ = state.finish_reconfigure_save(Ok(Reply::Configured(configured)));
        let finished_dest = state.active_stream_dest.take();
        let (restarted_dest, _, restarted_display) = state
            .take_pending_reconfigure_restart(
                finished_dest,
                &RecoveryPeer::for_window_test(),
                false,
            )
            .expect("should restart with updated privacy");
        assert!(!restarted_dest.privacy);
        assert_eq!(restarted_display.as_deref(), Some("phys-1"));

        // Case 2: Was non-privacy (false), user toggles Privacy Mode ON -> restarts with privacy=true.
        let reconfigure2 = Arc::new(ReconfigureControl::default());
        reconfigure2.set_ready(true);
        state.active_reconfigure = Some(reconfigure2);
        state.active_stream_dest = Some(ActiveStreamTarget {
            target: dev_id.clone(),
            app: Application {
                id: Some(1),
                name: "Desktop".to_string(),
            },
            privacy: false,
            route_id: None,
        });
        state.privacy_target = Some(dev_id.clone());
        assert!(state.begin_reconfigure_save().is_some());
        let _ = state.finish_reconfigure_save(Ok(Reply::Configured(device)));
        let finished_dest = state.active_stream_dest.take();
        let (restarted_dest, _, _) = state
            .take_pending_reconfigure_restart(
                finished_dest,
                &RecoveryPeer::for_window_test(),
                false,
            )
            .expect("should restart with privacy enabled");
        assert!(restarted_dest.privacy);
    }

    #[test]
    fn failed_host_port_update_reverts_toggle_input_dirty_and_bumps_rev() {
        let (tx, _rx) = tokio_mpsc::unbounded_channel();
        let mut state = MatteUiState::new(PathBuf::new(), tx, false);
        state.local_host.host_port = 50200;
        state.host_port_custom_enabled = false;
        state.host_port_input = "48989".to_string();
        state.host_port_dirty = true;
        let rev_before = state.host_port_toggle_rev;

        state.revert_host_port_controls();
        assert!(state.host_port_custom_enabled);
        assert_eq!(state.host_port_input, "50200");
        assert!(!state.host_port_dirty);
        assert_eq!(state.host_port_toggle_rev, rev_before + 1);

        // Falls back to DEFAULT_PORT when local_host.host_port == 0.
        state.local_host.host_port = 0;
        state.host_port_custom_enabled = true;
        state.host_port_input = "50200".to_string();
        state.host_port_dirty = true;
        state.revert_host_port_controls();
        assert!(!state.host_port_custom_enabled);
        assert_eq!(
            state.host_port_input,
            crate::devices::DEFAULT_PORT.to_string()
        );
        assert!(!state.host_port_dirty);
        assert_eq!(state.host_port_toggle_rev, rev_before + 2);
    }

    #[test]
    fn host_base_port_validation_rejects_reserved_48011_to_48013_collisions() {
        for valid in [1024u16, 47989, 48989, 65514] {
            assert!(is_valid_host_base_port(valid), "expected valid port {valid}");
        }
        for invalid in [
            1023u16, 65515, 47990, 47992, 48000, 48001, 48003, 48004, 48010, 48011, 48012, 48013,
            48016, 48018,
        ] {
            assert!(
                !is_valid_host_base_port(invalid),
                "expected invalid/colliding port {invalid}"
            );
        }
    }

    #[test]
    fn new_connection_modal_clears_previous_inputs_and_closes_context_menu() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut state = MatteUiState::new(PathBuf::from("PiuLink.Client.Rust.exe"), tx, false);
        state.new_invite_input = "hello".to_string();
        state.new_addr_input = "192.168.1.99".to_string();
        state.new_manual_port = "48989".to_string();
        state.new_name_input = "old".to_string();
        state.new_addr_error = "old error".to_string();
        state.menu_open = true;

        state.navigate_to_modal(ModalKind::NewConnection);
        assert!(!state.menu_open);
        assert!(state.new_invite_input.is_empty());
        assert!(state.new_addr_input.is_empty());
        assert!(state.new_manual_port.is_empty());
        assert!(state.new_name_input.is_empty());
        assert!(state.new_addr_error.is_empty());
        assert!(crate::devices::Invite::parse("hello").is_err());
    }

    #[test]
    fn settings_target_device_switches_between_global_default_and_saved_device() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut state = MatteUiState::new(PathBuf::from("PiuLink.Client.Rust.exe"), tx, false);
        state.devices.push(Device {
            id: Some("dev-1".to_string()),
            name: "Mac mini".to_string(),
            address: "192.168.1.46".to_string(),
            ..Device::default()
        });
        state.selected_id = "dev-1".to_string();
        assert_eq!(
            state.settings_target_device().map(|d| d.name.as_str()),
            Some("Mac mini")
        );
        state.settings_use_global_default = true;
        assert!(state.settings_target_device().is_none());
        // Home selected_device() still stays on Mac mini
        assert_eq!(
            state.selected_device().map(|d| d.name.as_str()),
            Some("Mac mini")
        );
    }

    #[test]
    fn local_machine_detection_flags_loopback_and_localhost() {
        let local_ip = Device {
            name: "LocalPC".to_string(),
            address: "127.0.0.1:48989".to_string(),
            ..Device::default()
        };
        let local_name = Device {
            name: "LocalHost".to_string(),
            address: "localhost".to_string(),
            ..Device::default()
        };
        let remote_lan = Device {
            name: "piu的Mac mini".to_string(),
            address: "192.168.1.46".to_string(),
            ..Device::default()
        };
        let remote_p2p_tunnel = Device {
            name: "SK-20240922SNKU".to_string(),
            address: "127.141.72.134".to_string(),
            ..Device::default()
        };
        let remote_p2p_tunnel_port = Device {
            name: "SK-20240922SNKU".to_string(),
            address: "127.141.72.134:48989".to_string(),
            ..Device::default()
        };
        assert!(is_local_machine_device(&local_ip));
        assert!(is_local_machine_device(&local_name));
        assert!(!is_local_machine_device(&remote_lan));
        assert!(!is_local_machine_device(&remote_p2p_tunnel));
        assert!(!is_local_machine_device(&remote_p2p_tunnel_port));
        assert!(!crate::devices::is_self_host_address("127.141.72.134"));
        assert!(!crate::devices::matches_self_host_address("127.141.72.134"));
        assert!(!crate::devices::matches_self_host_address("127.141.72.134:48989"));
    }

    #[test]
    fn local_hostname_detection_and_p2p_virtual_loopback_exclusion() {
        let local_name = std::env::var("COMPUTERNAME")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .expect("COMPUTERNAME should be set on Windows");

        assert!(crate::devices::matches_self_host_address(&local_name));
        assert!(crate::devices::matches_self_host_address(
            &local_name.to_ascii_lowercase()
        ));
        assert!(crate::devices::matches_self_host_address(&format!(
            "{local_name}.local"
        )));
        assert!(crate::devices::matches_self_host_address(&format!(
            "{}.LOCAL:48989",
            local_name.to_ascii_lowercase()
        )));
        assert!(!crate::devices::matches_self_host_address(&format!(
            "{local_name}-remote"
        )));

        let by_hostname = Device {
            name: "Other".to_string(),
            address: format!("{local_name}:48989"),
            ..Device::default()
        };
        let by_mdns = Device {
            name: "Other".to_string(),
            address: format!("{}.local", local_name.to_ascii_lowercase()),
            ..Device::default()
        };
        let p2p_loopback_same_name = Device {
            name: local_name,
            address: "127.141.72.134:48989".to_string(),
            ..Device::default()
        };
        assert!(is_local_machine_device(&by_hostname));
        assert!(is_local_machine_device(&by_mdns));
        assert!(!is_local_machine_device(&p2p_loopback_same_name));
        assert!(!crate::devices::matches_self_host_address("127.141.72.134"));
        assert!(!crate::devices::is_self_host_address("127.141.72.134"));
    }
