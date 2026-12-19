use super::*;
use super::tests_helpers::*;

    #[test]
    fn plan_b_in_window_cockpit_tokens_and_no_standalone_console() {
        let css = &*FULL_MATTE_CSS;
        for token in crate::matte_theme::PLAN_B_CSS_TOKENS {
            assert!(
                css.contains(token),
                "missing Plan B token in FULL_MATTE_CSS: {token}"
            );
        }
        assert!(css.contains(".p-bento-grid"));
        assert!(css.contains(".p-cockpit-shell"));
        assert!(css.contains(".p-host-status-bar"));
        assert!(css.contains("@media (max-width: 920px)"));

        #[component]
        fn CockpitHarness(props: HarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("cockpit harness state initialized once")
            });
            rsx! {
                div {
                    InWindowSettingsCockpit { state }
                    HomeFooterBar { state }
                }
            }
        }

        let (mut s, _rx) = populated_state();
        s.navigate_to_modal(ModalKind::Settings);
        s.set_settings_scope(SettingsScope::Host);
        let props = HarnessProps {
            init: Arc::new(Mutex::new(Some(s))),
            render_menu: false,
            render_modal: false,
        };
        let mut dom = VirtualDom::new_with_props(CockpitHarness, props);
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        // 3-region Bento Cockpit structure matches master_2
        assert!(collector.has_class("p-cockpit-shell"));
        assert!(collector.has_class("p-host-status-bar"));
        assert!(collector.has_class("p-bento-grid"));
        assert!(collector.has_class("p-bento-display"));
        assert!(collector.has_class("p-bento-security"));
        assert!(collector.has_class("p-bento-engine"));

        // NO redundant inner status grid or duplicate back button
        assert!(
            !collector.has_class("p-host-status-grid"),
            "InWindowSettingsCockpit must not render redundant inner p-host-status-grid"
        );
        assert!(
            !collector.has_class("p-topbar-back"),
            "InWindowSettingsCockpit must not render a duplicate back button"
        );
        assert!(
            !collector.has_text("← 返回设备"),
            "InWindowSettingsCockpit must not duplicate ← 返回设备"
        );

        // NO literal developer text or stale tab names
        for forbidden in [
            "Plan B",
            "驾驶舱",
            "同窗无缝切换",
            "客户端设置",
            "被控端设置",
            "安全与授权",
            "显示与运行",
            "网络与端口",
            "全部被控端与引擎设置",
        ] {
            assert!(
                !collector.has_text(forbidden),
                "Bento Cockpit must not contain old/developer text: {forbidden}"
            );
        }

        // V6.6 design tokens & aligned Annotated Section Grid CSS must be present
        for v66_marker in [
            "#f5f7fb",
            "#0e1420",
            "#181f2e",
            "#315fdf",
            "#3261e7",
            "#e5eaf1",
            "#2c374b",
            ".v6-roleseg",
            ".v6-subtabs",
            ".sec-row",
        ] {
            assert!(
                css.contains(v66_marker),
                "missing V6.6 design marker in FULL_MATTE_CSS: {v66_marker}"
            );
        }

        // V6.6 3-scope role switcher + crisp 4-tab Host sub-tabs directly in .v6-set-top
        for role_label in ["控制远端", "本机被控", "通用与诊断"] {
            assert!(
                collector.has_text(role_label),
                "missing V6.6 role switcher label: {role_label}"
            );
        }
        for tab_label in [
            "安全与访问",
            "编码与采集",
            "屏幕与声音",
            "网络与传输",
        ] {
            assert!(
                collector.has_text(tab_label),
                "missing Host Cockpit V6.6 sub-tab label: {tab_label}"
            );
        }

        // Every Bento interactive control is rendered & wired
        for act in [
            "bento-copy-invite",
            "bento-qr",
            "bento-service-toggle",
            "bento-vdd-isolation",
            "bento-static-10hz",
            "bento-default-display",
            "bento-encoder-auto",
            "bento-encoder-nvenc",
            "bento-encoder-qsv",
            "bento-encoder-software",
            "bento-device-action",
            "bento-edit-password",
            "bento-lock-wake",
            "bento-audio-route",
            "bento-vigem-status",
            "bento-p2p",
            "bento-autostart",
            "bento-check-update",
            "bento-client-prefs",
        ] {
            assert!(
                collector.has_data_act(act),
                "missing Bento interactive control data-act={act}"
            );
        }

        // Verify HostPassword modal and Client scope in-window render cleanly without panic
        let (mut ms, _rx) = populated_state();
        ms.modal = ModalKind::HostPassword;
        render_harness(ms, false, true);

        let (mut cs, _rx) = populated_state();
        cs.modal = ModalKind::Settings;
        cs.settings_scope = SettingsScope::Client;
        let client_dom = render_and_collect_classes(cs, false, true);
        assert!(client_dom.has_class("p-cockpit-client-card"));
        assert!(!client_dom.has_class("pl-modal-backdrop"));
        assert!(!client_dom.has_text("客户端设置"));
        assert!(!client_dom.has_text("被控端设置"));
        assert!(client_dom.has_text("画面与声音"));
        assert!(client_dom.has_text("输入与外设"));
        assert!(client_dom.has_class("sec-row"));
    }

    #[test]
    fn bento_cockpit_control_clicks_update_state() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();
        dioxus::html::set_event_converter(Box::new(dioxus::html::SerializedHtmlEventConverter));
        #[derive(Clone)]
        struct ClickHarnessProps {
            init: Arc<Mutex<Option<MatteUiState>>>,
            probe: Arc<Mutex<Option<Signal<MatteUiState>>>>,
        }
        impl PartialEq for ClickHarnessProps {
            fn eq(&self, _other: &Self) -> bool {
                false
            }
        }

        #[component]
        fn ClickHarness(props: ClickHarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("click harness state initialized once")
            });
            *props.probe.lock().unwrap() = Some(state);
            rsx! {
                div {
                    InWindowSettingsCockpit { state }
                }
            }
        }

        let (mut s, _rx) = populated_state();
        s.navigate_to_modal(ModalKind::Settings);
        s.set_settings_scope(SettingsScope::Host);
        let probe: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
        let props = ClickHarnessProps {
            init: Arc::new(Mutex::new(Some(s))),
            probe: probe.clone(),
        };
        let mut dom = VirtualDom::new_with_props(ClickHarness, props);
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        // Verify every click listener is registered in the VirtualDom
        let click_ids: Vec<dioxus::dioxus_core::ElementId> = collector
            .event_listeners
            .iter()
            .filter(|(name, _)| *name == "click")
            .map(|(_, id)| *id)
            .collect();
        assert!(
            click_ids.len() >= 10,
            "expected >= 10 click listeners in Bento Cockpit, found {}",
            click_ids.len()
        );

        let change_ids: Vec<dioxus::dioxus_core::ElementId> = collector
            .event_listeners
            .iter()
            .filter(|(name, _)| *name == "change")
            .map(|(_, id)| *id)
            .collect();
        assert!(
            change_ids.len() >= 8,
            "expected >= 8 change listeners (toggles + dropdowns) in Bento Cockpit, found {}",
            change_ids.len()
        );

        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();
        dioxus::html::set_event_converter(Box::new(dioxus::html::SerializedHtmlEventConverter));
        let make_click = || {
            dioxus::dioxus_core::Event::new(
                std::rc::Rc::new(dioxus::html::PlatformEventData::new(Box::new(
                    dioxus::html::SerializedMouseData::default(),
                ))) as std::rc::Rc<dyn std::any::Any>,
                true,
            )
        };

        // Dispatch real click event on `bento-encoder-nvenc` and confirm state mutates
        let nvenc_id = *collector
            .act_element_ids
            .get("bento-encoder-nvenc")
            .expect("bento-encoder-nvenc element id");
        dom.runtime().handle_event("click", make_click(), nvenc_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            assert_eq!(sig.read().host_encoder_mode, "nvenc");
            assert_eq!(sig.read().draft_settings.video_codec, "hevc");
        });

        // Dispatch real click event on `bento-edit-password` -> opens HostPassword modal
        let pwd_id = *collector
            .act_element_ids
            .get("bento-edit-password")
            .expect("bento-edit-password element id");
        dom.runtime().handle_event("click", make_click(), pwd_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            assert_eq!(sig.read().modal, ModalKind::HostPassword);
        });

        // Dispatch real click event on `bento-client-prefs` -> stays in unified in-window Settings with Client scope
        let prefs_id = *collector
            .act_element_ids
            .get("bento-client-prefs")
            .expect("bento-client-prefs element id");
        dom.runtime().handle_event("click", make_click(), prefs_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            assert_eq!(sig.read().modal, ModalKind::Settings);
            assert_eq!(sig.read().settings_scope, SettingsScope::Client);
        });

        // Switch back to Host scope via the in-window segmented pill (`cockpit-scope-host`)
        let scope_host_id = *collector
            .act_element_ids
            .get("cockpit-scope-host")
            .expect("cockpit-scope-host element id");
        dom.runtime().handle_event("click", make_click(), scope_host_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            assert_eq!(sig.read().modal, ModalKind::Settings);
            assert_eq!(sig.read().settings_scope, SettingsScope::Host);
        });
    }

    #[test]
    fn home_host_card_cockpit_button_routes_to_in_window_settings() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();
        dioxus::html::set_event_converter(Box::new(dioxus::html::SerializedHtmlEventConverter));

        #[derive(Clone)]
        struct HomeCardProps {
            init: Arc<Mutex<Option<MatteUiState>>>,
            probe: Arc<Mutex<Option<Signal<MatteUiState>>>>,
        }
        impl PartialEq for HomeCardProps {
            fn eq(&self, _other: &Self) -> bool {
                false
            }
        }

        #[component]
        fn HomeCardHarness(props: HomeCardProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("home card state initialized once")
            });
            *props.probe.lock().unwrap() = Some(state);
            rsx! {
                div {
                    HomeHostCard { state }
                }
            }
        }

        let (s, _rx) = populated_state();
        let probe: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
        let mut dom = VirtualDom::new_with_props(
            HomeCardHarness,
            HomeCardProps {
                init: Arc::new(Mutex::new(Some(s))),
                probe: probe.clone(),
            },
        );
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        let btn_id = *collector
            .act_element_ids
            .get("home-host-cockpit")
            .expect("home-host-cockpit button id");
        let click = dioxus::dioxus_core::Event::new(
            std::rc::Rc::new(dioxus::html::PlatformEventData::new(Box::new(
                dioxus::html::SerializedMouseData::default(),
            ))) as std::rc::Rc<dyn std::any::Any>,
            true,
        );
        dom.runtime().handle_event("click", click, btn_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            assert_eq!(sig.read().modal, ModalKind::Settings);
            assert_eq!(sig.read().settings_scope, SettingsScope::Host);
        });
    }

    #[test]
    fn proactive_password_prompt_opens_modal_when_no_password() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();
        dioxus::html::set_event_converter(Box::new(dioxus::html::SerializedHtmlEventConverter));

        #[derive(Clone)]
        struct NoPwdProps {
            init: Arc<Mutex<Option<MatteUiState>>>,
            probe: Arc<Mutex<Option<Signal<MatteUiState>>>>,
        }
        impl PartialEq for NoPwdProps {
            fn eq(&self, _other: &Self) -> bool {
                false
            }
        }

        #[component]
        fn NoPwdHarness(props: NoPwdProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("no-pwd state initialized once")
            });
            *props.probe.lock().unwrap() = Some(state);
            rsx! {
                div {
                    InWindowSettingsCockpit { state }
                }
            }
        }

        let (mut s, _rx) = populated_state();
        s.local_host.has_password = false;
        s.local_host.enabled = false;
        s.local_host.link = None;
        s.navigate_to_modal(ModalKind::Settings);
        s.set_settings_scope(SettingsScope::Host);

        let probe: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
        let mut dom = VirtualDom::new_with_props(
            NoPwdHarness,
            NoPwdProps {
                init: Arc::new(Mutex::new(Some(s))),
                probe: probe.clone(),
            },
        );
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        let copy_id = *collector
            .act_element_ids
            .get("bento-copy-invite")
            .expect("bento-copy-invite element id");
        let click = dioxus::dioxus_core::Event::new(
            std::rc::Rc::new(dioxus::html::PlatformEventData::new(Box::new(
                dioxus::html::SerializedMouseData::default(),
            ))) as std::rc::Rc<dyn std::any::Any>,
            true,
        );
        dom.runtime().handle_event("click", click, copy_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            let st = sig.read();
            assert_eq!(st.modal, ModalKind::HostPassword);
            assert!(st.local_host_error.contains("请先设置本机访问密码"));
        });
    }

    #[test]
    fn not_ready_host_starts_service_instead_of_prompting_password_loop() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _guard = rt.enter();
        #[derive(Props, Clone)]
        struct NotReadyProps {
            init: Arc<Mutex<Option<MatteUiState>>>,
            probe: Arc<Mutex<Option<Signal<MatteUiState>>>>,
        }
        impl PartialEq for NotReadyProps {
            fn eq(&self, _: &Self) -> bool {
                true
            }
        }
        #[component]
        fn NotReadyHarness(props: NotReadyProps) -> Element {
            let state = use_signal(move || props.init.lock().unwrap().take().unwrap());
            *props.probe.lock().unwrap() = Some(state);
            rsx! {
                div {
                    InWindowSettingsCockpit { state }
                }
            }
        }

        let (mut s, _rx) = populated_state();
        s.local_host.ready = false;
        s.local_host.has_password = false;
        s.local_host.enabled = false;
        s.local_host.link = None;
        s.navigate_to_modal(ModalKind::Settings);
        s.set_settings_scope(SettingsScope::Host);

        let probe: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
        let mut dom = VirtualDom::new_with_props(
            NotReadyHarness,
            NotReadyProps {
                init: Arc::new(Mutex::new(Some(s))),
                probe: probe.clone(),
            },
        );
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        let copy_id = *collector
            .act_element_ids
            .get("bento-copy-invite")
            .expect("bento-copy-invite element id");
        let click = dioxus::dioxus_core::Event::new(
            std::rc::Rc::new(dioxus::html::PlatformEventData::new(Box::new(
                dioxus::html::SerializedMouseData::default(),
            ))) as std::rc::Rc<dyn std::any::Any>,
            true,
        );
        dom.runtime().handle_event("click", click, copy_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            let st = sig.read();
            assert_ne!(
                st.modal,
                ModalKind::HostPassword,
                "must NOT prompt for host password before Host is ready"
            );
            assert!(
                !st.local_host_error.contains("请先设置本机访问密码"),
                "must NOT show missing-password error when !host.ready"
            );
            assert!(
                st.local_host_busy,
                "must mark local_host_busy while auto-starting Host and polling"
            );
        });
    }

    #[test]
    fn localize_host_error_translates_all_backend_errors() {
        let cases = [
            "Host password is required for this operation.",
            "Current password is required.",
            "Password must be 8 to 128 characters without control characters.",
            "Too many failed password attempts. Please wait 60 seconds and try again.",
            "Invalid password",
            "Host password is incorrect.",
            "No host password is configured.",
        ];
        for raw in cases {
            let zh = localize_host_error(raw, Locale::ZhCn);
            assert!(
                !zh.is_ascii(),
                "Chinese locale must localize backend error '{raw}', got '{zh}'"
            );
            let en = localize_host_error(raw, Locale::EnUs);
            assert!(!en.is_empty());
            assert!(en.is_ascii());
        }
    }

    #[test]
    fn stale_apps_reply_is_discarded_when_selected_host_changes_in_flight() {
        let (mut s, _rx) = populated_state();
        let target_a = s.devices[0].target().to_owned();
        let target_b = s.devices[1].target().to_owned();
        s.selected_id = target_a.clone();
        s.apps.clear();
        s.app_host_id = None;
        s.apps_target = None;
        s.modal = ModalKind::None;
        s.apps_request_target = Some(target_a.clone());

        // User switches from Host A to Host B while Host A's app list is still in flight.
        s.selected_id = target_b.clone();
        let req = s.apps_request_target.take();
        let applied = s.apply_apps_reply(
            req,
            "host-a-id".to_string(),
            vec![Application {
                name: "Host A Only App".to_string(),
                id: Some(99),
            }],
        );
        assert!(
            !applied,
            "stale app-list reply for Host A must be discarded after switching to Host B"
        );
        assert_eq!(s.modal, ModalKind::None);
        assert!(s.apps.is_empty());
        assert_eq!(s.app_host_id, None);
        assert_eq!(s.apps_target, None);

        // When Host A is still selected, the response applies and binds the modal to Host A.
        s.selected_id = target_a.clone();
        let applied_a = s.apply_apps_reply(
            Some(target_a.clone()),
            "host-a-id".to_string(),
            vec![Application {
                name: "Host A Only App".to_string(),
                id: Some(99),
            }],
        );
        assert!(applied_a);
        assert_eq!(s.modal, ModalKind::Apps);
        assert_eq!(s.apps_target.as_deref(), Some(target_a.as_str()));
        assert_eq!(s.app_host_id.as_deref(), Some("host-a-id"));

        // Even if selected_id later changes while the Apps modal is open, launch/stop actions
        // remain bound to Host A rather than silently targeting Host B.
        s.selected_id = target_b;
        assert_eq!(s.apps_modal_target(), target_a);
        assert_eq!(
            s.apps_modal_device().map(|d| d.name.as_str()),
            Some("工作站 A")
        );
    }

    #[test]
    fn host_bento_renders_all_authorized_devices_without_four_device_cap() {
        let (mut s, _rx) = populated_state();
        s.auth_devices = (1..=6)
            .map(|i| AuthorizedDeviceSummary {
                fingerprint: format!("{i:064x}"),
                name: format!("Paired Device #{i}"),
                trusted: i % 2 == 0,
                last_connected: "2026-12-12T10:00:00Z".to_string(),
            })
            .collect();
        s.modal = ModalKind::Settings;
        s.settings_scope = SettingsScope::Host;

        #[component]
        fn BentoHarness(props: HarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("bento state initialized once")
            });
            rsx! {
                div {
                    InWindowSettingsCockpit { state }
                }
            }
        }

        let props = HarnessProps {
            init: Arc::new(Mutex::new(Some(s))),
            render_menu: false,
            render_modal: false,
        };
        let mut dom = VirtualDom::new_with_props(BentoHarness, props);
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        let rendered_text = collector.texts.join("\n");
        for i in 1..=6 {
            let expected = format!("Paired Device #{i}");
            assert!(
                rendered_text.contains(&expected),
                "host bento must render all authorized devices without 4-device truncation; missing {expected}"
            );
        }
    }

    #[test]
    fn declined_authorized_device_removal_does_not_report_success_notice() {
        let declined = settings::AuthorizedDeviceChange {
            devices: Vec::new(),
            declined: true,
        };
        let notice = resolve_authorized_device_change_notice(&declined, "已移除该设备授权");
        assert_ne!(notice, "已移除该设备授权");
        assert_eq!(notice, "已取消本机确认");

        let confirmed = settings::AuthorizedDeviceChange {
            devices: Vec::new(),
            declined: false,
        };
        let ok_notice = resolve_authorized_device_change_notice(&confirmed, "已移除该设备授权");
        assert_eq!(ok_notice, "已移除该设备授权");
    }

    #[test]
    fn host_settings_five_tabs_render_bento_grid_and_respond_to_clicks() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();
        dioxus::html::set_event_converter(Box::new(dioxus::html::SerializedHtmlEventConverter));

        #[derive(Clone)]
        struct HostTabHarnessProps {
            init: Arc<Mutex<Option<MatteUiState>>>,
            probe: Arc<Mutex<Option<Signal<MatteUiState>>>>,
        }
        impl PartialEq for HostTabHarnessProps {
            fn eq(&self, _other: &Self) -> bool {
                false
            }
        }

        #[component]
        fn HostTabHarness(props: HostTabHarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("host tab harness state initialized once")
            });
            *props.probe.lock().unwrap() = Some(state);
            rsx! {
                div {
                    InWindowSettingsCockpit { state }
                }
            }
        }

        let make_click = || {
            dioxus::dioxus_core::Event::new(
                std::rc::Rc::new(dioxus::html::PlatformEventData::new(Box::new(
                    dioxus::html::SerializedMouseData::default(),
                ))) as std::rc::Rc<dyn std::any::Any>,
                true,
            )
        };

        let (mut s, _rx) = populated_state();
        s.modal = ModalKind::Settings;
        s.settings_scope = SettingsScope::Host;
        s.host_tab = HostSettingsTab::Security;
        s.local_host.installed = true;
        s.local_host.ready = true;
        s.local_host.companion_listening = true;

        let probe: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
        let mut dom = VirtualDom::new_with_props(
            HostTabHarness,
            HostTabHarnessProps {
                init: Arc::new(Mutex::new(Some(s))),
                probe: probe.clone(),
            },
        );
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        // Verify V6.6 Host sub-tab buttons exist in .v6-set-top
        assert!(collector.has_class("p-host-bento-grid"));
        for tab_act in [
            "host-tab-security",
            "host-tab-video",
            "host-tab-display",
            "host-tab-network",
        ] {
            assert!(
                collector.has_data_act(tab_act),
                "missing host tab button data-act={tab_act}"
            );
        }

        // Click through every Host sub-tab and verify host_tab transitions cleanly
        for (act, expected_tab) in [
            ("host-tab-video", HostSettingsTab::VideoEncoder),
            ("host-tab-display", HostSettingsTab::DisplayRuntime),
            ("host-tab-network", HostSettingsTab::Network),
            ("host-tab-security", HostSettingsTab::Security),
        ] {
            let id = *collector
                .act_element_ids
                .get(act)
                .unwrap_or_else(|| panic!("missing element id for {act}"));
            dom.runtime().handle_event("click", make_click(), id);
            let _ = dom.render_immediate_to_vec();
            dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
                let sig = probe.lock().unwrap().expect("signal captured");
                assert_eq!(sig.read().host_tab, expected_tab);
            });
        }

        // Verify key controls inside each tab when rendered directly
        for (tab, required_acts) in [
            (
                HostSettingsTab::VideoEncoder,
                vec![
                    "host-engine-capture",
                    "host-engine-encoder",
                    "host-engine-hevc",
                    "host-engine-av1",
                    "host-save-engine-video",
                    "host-save-restart-engine",
                ],
            ),
            (
                HostSettingsTab::DisplayRuntime,
                vec!["host-engine-stream-audio"],
            ),
            (
                HostSettingsTab::Network,
                vec!["host-engine-upnp", "host-save-engine-net"],
            ),
            (
                HostSettingsTab::FilesService,
                vec!["host-save-file-inbox", "host-restart-engine"],
            ),
        ] {
            let (mut ts, _rx) = populated_state();
            ts.modal = ModalKind::Settings;
            ts.settings_scope = SettingsScope::Host;
            ts.host_tab = tab;
            ts.local_host.installed = true;
            ts.local_host.ready = true;
            let p2: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
            let mut d2 = VirtualDom::new_with_props(
                HostTabHarness,
                HostTabHarnessProps {
                    init: Arc::new(Mutex::new(Some(ts))),
                    probe: p2,
                },
            );
            let mut c2 = MutationAttrCollector::default();
            d2.rebuild(&mut c2);
            assert!(c2.has_class("p-host-bento-grid"));
            for act in required_acts {
                assert!(
                    c2.has_data_act(act),
                    "tab {tab:?} missing expected control data-act={act}"
                );
            }
        }
    }

    #[test]
    fn bento_qr_auto_enables_invite_and_no_password_prompts_jump_to_security() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let _enter = rt.enter();
        dioxus::html::set_event_converter(Box::new(dioxus::html::SerializedHtmlEventConverter));

        #[derive(Clone)]
        struct QrHarnessProps {
            init: Arc<Mutex<Option<MatteUiState>>>,
            probe: Arc<Mutex<Option<Signal<MatteUiState>>>>,
            show_modal: bool,
        }
        impl PartialEq for QrHarnessProps {
            fn eq(&self, _other: &Self) -> bool {
                false
            }
        }

        #[component]
        fn QrHarness(props: QrHarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("qr harness state initialized once")
            });
            *props.probe.lock().unwrap() = Some(state);
            rsx! {
                div {
                    if props.show_modal {
                        ModalOverlay { state }
                    } else {
                        InWindowSettingsCockpit { state }
                    }
                }
            }
        }

        let make_click = || {
            dioxus::dioxus_core::Event::new(
                std::rc::Rc::new(dioxus::html::PlatformEventData::new(Box::new(
                    dioxus::html::SerializedMouseData::default(),
                ))) as std::rc::Rc<dyn std::any::Any>,
                true,
            )
        };

        // Case 1: has_password = true, link = None, busy = false -> clicking bento-qr navigates to HostInviteQr & sets local_host_busy = true
        let (mut s, _rx) = populated_state();
        s.modal = ModalKind::Settings;
        s.settings_scope = SettingsScope::Host;
        s.host_tab = HostSettingsTab::Security;
        s.local_host.has_password = true;
        s.local_host.link = None;
        s.local_host_busy = false;
        let probe: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
        let mut dom = VirtualDom::new_with_props(
            QrHarness,
            QrHarnessProps {
                init: Arc::new(Mutex::new(Some(s))),
                probe: probe.clone(),
                show_modal: false,
            },
        );
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);

        let qr_id = *collector
            .act_element_ids
            .get("bento-qr")
            .expect("bento-qr element id");
        dom.runtime().handle_event("click", make_click(), qr_id);
        let _ = dom.render_immediate_to_vec();

        dom.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe.lock().unwrap().expect("signal captured");
            let st = sig.read();
            assert_eq!(st.modal, ModalKind::HostInviteQr);
            assert!(
                st.local_host_busy,
                "clicking bento-qr with password & no link must auto-enable invite in background"
            );
        });

        // Case 2: HostInviteQr when !has_password -> shows Chinese prompt + 1-click button to jump to Security password box
        let (mut s2, _rx2) = populated_state();
        s2.modal = ModalKind::HostInviteQr;
        s2.local_host.has_password = false;
        s2.local_host.link = None;
        s2.settings_scope = SettingsScope::Client;
        s2.host_tab = HostSettingsTab::Network;
        let probe2: Arc<Mutex<Option<Signal<MatteUiState>>>> = Arc::new(Mutex::new(None));
        let mut dom2 = VirtualDom::new_with_props(
            QrHarness,
            QrHarnessProps {
                init: Arc::new(Mutex::new(Some(s2))),
                probe: probe2.clone(),
                show_modal: true,
            },
        );
        let mut collector2 = MutationAttrCollector::default();
        dom2.rebuild(&mut collector2);

        assert!(
            collector2.has_text("请先设置本机连接密码"),
            "HostInviteQr without password must show localized Chinese prompt"
        );
        let goto_id = *collector2
            .act_element_ids
            .get("qr-goto-set-password")
            .expect("qr-goto-set-password button id");
        dom2.runtime().handle_event("click", make_click(), goto_id);
        let _ = dom2.render_immediate_to_vec();

        dom2.runtime().on_scope(dioxus::dioxus_core::ScopeId::ROOT, || {
            let sig = probe2.lock().unwrap().expect("signal captured");
            let st = sig.read();
            assert_eq!(st.modal, ModalKind::Settings);
            assert_eq!(st.settings_scope, SettingsScope::Host);
            assert_eq!(st.host_tab, HostSettingsTab::Security);
        });
    }

    #[test]
    fn host_cockpit_zero_duplicate_cards_across_tabs() {
        // Tab 1 (概览与安全): each paired device appears exactly ONCE (no duplicate 已授权设备 card)
        let (mut s, _rx) = populated_state();
        s.modal = ModalKind::Settings;
        s.settings_scope = SettingsScope::Host;
        s.host_tab = HostSettingsTab::Security;
        s.auth_devices = vec![AuthorizedDeviceSummary {
            fingerprint: "deadbeef".to_string(),
            name: "Unique-Client-MacBook".to_string(),
            trusted: true,
            last_connected: "2026-12-14T00:00:00Z".to_string(),
        }];
        let c1 = render_and_collect_classes(s, false, true);
        let device_occurrences = c1
            .texts
            .iter()
            .filter(|t| t.contains("Unique-Client-MacBook"))
            .count();
        assert_eq!(
            device_occurrences, 1,
            "paired device must appear exactly ONCE in Tab 1 (zero duplicate device list)"
        );
        assert!(c1.has_class("p-bento-grid"));
        assert!(!c1.has_class("p-host-status-grid"));

        // Tab 2 (视频与编码): Hero Bento is NOT duplicated above video cards
        let (mut s2, _rx2) = populated_state();
        s2.modal = ModalKind::Settings;
        s2.settings_scope = SettingsScope::Host;
        s2.host_tab = HostSettingsTab::VideoEncoder;
        let c2 = render_and_collect_classes(s2, false, true);
        assert!(
            !c2.has_class("p-bento-grid"),
            "Hero Bento must only appear on Tab 1 (概览与安全), not duplicated on Tab 2"
        );
        assert!(c2.has_data_act("host-engine-encoder"));
    }
