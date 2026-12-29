use super::*;


pub(super)     fn sample_device(id: &str, name: &str, addr: &str) -> Device {
        Device {
            id: Some(id.to_string()),
            name: name.to_string(),
            address: addr.to_string(),
            display_id: Some("display_1".to_string()),
            stream_settings: Some(StreamSettings::default()),
            created_at: Some("2026-12-01T00:00:00Z".to_string()),
            last_connected_at: Some("2026-12-12T10:00:00Z".to_string()),
            recent_applications: Some(vec!["Desktop".to_string(), "Steam".to_string()]),
            recent_apps: Some(vec![Application {
                name: "Desktop".to_string(),
                id: Some(1),
            }]),
            favorite_apps: Some(std::collections::BTreeMap::from([(
                "host-1".to_string(),
                BTreeSet::from([1u32]),
            )])),
            has_unlock_credential: true,
            custom_name: false,
        }
    }

pub(super)     fn populated_state() -> (MatteUiState, tokio_mpsc::UnboundedReceiver<UiEvent>) {
        let (tx, rx) = tokio_mpsc::unbounded_channel();
        let mut s = MatteUiState::new(PathBuf::from("PiuLink.Client.Rust.exe"), tx, false);
        let id1 = Uuid::new_v4().to_string();
        let id2 = Uuid::new_v4().to_string();
        s.devices = vec![
            sample_device(&id1, "工作站 A", "192.168.1.10"),
            sample_device(&id2, "客厅主机", "192.168.1.20"),
        ];
        s.selected_id = id1;
        s.app_host_id = Some("host-1".to_string());
        s.apps = vec![
            Application { name: "Desktop".to_string(), id: Some(1) },
            Application { name: "Steam Big Picture".to_string(), id: Some(2) },
            Application { name: "Windows Terminal".to_string(), id: Some(3) },
            Application { name: "Blender".to_string(), id: Some(4) },
        ];
        s.displays = vec![
            Display {
                name: "主显示器 4K".to_string(),
                device_id: "display_1".to_string(),
                is_primary: true,
                is_virtual: false,
                width: Some(3840),
                height: Some(2160),
                scale_percent: Some(150),
                scale_options: vec![100, 125, 150, 200],
                supports_window_gathering: Some(true),
                supports_display_scaling: Some(true),
                ..Display::default()
            },
            Display {
                name: "PiuLink 超级隐私屏".to_string(),
                device_id: "vdd_0".to_string(),
                is_primary: false,
                is_virtual: true,
                supports_exclusive_capture: Some(true),
                width: Some(2560),
                height: Some(1440),
                scale_options: vec![100, 125, 150],
                supports_window_gathering: Some(true),
                supports_display_scaling: Some(true),
                ..Display::default()
            },
        ];
        s.local_host = LocalHostSummary {
            installed: true,
            ready: true,
            service_stopped: false,
            stream_service_running: true,
            stream_service_state: Some("Running".to_string()),
            stream_port_listening: true,
            stream_engine_issue: None,
            host_daemon_connected: true,
            enabled: true,
            link: Some(Zeroizing::new("https://atipiu.org:8443/piulink/join#test-token".into())),
            approval_id: Some(Uuid::new_v4()),
            approval_label: Some("iPad Pro".to_string()),
            has_password: true,
            remote_code: "482917305".to_string(),
            temp_password: "ab34cd".to_string(),
            temp_password_rotation_mode: "afterUse".to_string(),
            temp_password_rotation_minutes: 30,
            temp_password_updated_at_epoch_secs: 0,
            public_enabled: true,
            host_port: 47989,
            addresses: vec!["192.168.1.50".to_string()],
            host_fingerprint: Some("ABCD1234".to_string()),
            authorized_device_count: Some(2),
            auto_start: true,
            silent_start: true,
            recover_windows: true,
            exclusive_display: false,
            smart_display: true,
            static_low_hz: false,
            session_guardian: true,
            auto_unlock_enabled: true,
            vdd_installed: true,
            vdd_enabled: true,
            vdd_status: "已启用".to_string(),
            has_physical_display: true,
            display_ready: true,
            mic_ready: false,
            mic_has_package: true,
            mic_status: "待安装".to_string(),
            speaker_ready: false,
            speaker_has_package: false,
            speaker_status: "Not installed".to_string(),
            tailscale_ready: true,
            tailscale_ip: Some("100.64.0.9".to_string()),
            ssh_running: true,
            ssh_status: "运行中".to_string(),
            ssh_username: "atipiu".to_string(),
            ssh_port: 22,
            active_stream_count: 1,
            active_stream_fingerprints: Vec::new(),
            vigembus_installed: None,
            companion_listening: true,
            file_transfer_listening: true,
            file_inbox: r"C:\Users\Public\Downloads".to_string(),
            rendezvous_servers: piulink_host_core::access_authority::default_rendezvous_servers(),
        };
        s.auth_devices = vec![
            AuthorizedDeviceSummary {
                fingerprint: "AB".repeat(32),
                name: "MacBook Air".to_string(),
                trusted: true,
                last_connected: "2026-12-12T10:00:00Z".to_string(),
            },
            AuthorizedDeviceSummary {
                fingerprint: "CD".repeat(32),
                name: "Android Tablet".to_string(),
                trusted: false,
                last_connected: String::new(),
            },
        ];
        s.host_languages = settings::HostLanguagesState {
            selected: "zh-CN".to_string(),
            options: piulink_matte_ui::i18n::supported_languages()
                .iter()
                .map(|lang| settings::HostLanguageOption {
                    code: lang.code.clone(),
                    display_name: lang.name.clone(),
                })
                .collect(),
        };
        s.transfers = vec![
            TransferItem {
                id: 1,
                name: "demo.zip".to_string(),
                detail: "正在发送 1/1".to_string(),
                progress: 45.0,
                status: TransferStatus::Sending,
                cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            },
            TransferItem {
                id: 2,
                name: "notes.txt".to_string(),
                detail: "远端已确认保存".to_string(),
                progress: 100.0,
                status: TransferStatus::Done,
                cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            },
            TransferItem {
                id: 3,
                name: "broken.bin".to_string(),
                detail: "连接中断".to_string(),
                progress: 0.0,
                status: TransferStatus::Failed,
                cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            },
        ];
        (s, rx)
    }

    #[derive(Clone)]
pub(super)     struct HarnessProps {
        pub(super) init: Arc<Mutex<Option<MatteUiState>>>,
        pub(super) render_menu: bool,
        pub(super) render_modal: bool,
    }

    impl PartialEq for HarnessProps {
        fn eq(&self, _other: &Self) -> bool {
            false
        }
    }

pub(super)     fn render_harness(state: MatteUiState, render_menu: bool, render_modal: bool) {
        #[component]
        fn Harness(props: HarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("harness state initialized once")
            });
            let in_settings_cockpit = state.read().modal == ModalKind::Settings;
            rsx! {
                div {
                    if in_settings_cockpit {
                        InWindowSettingsCockpit { state }
                    } else {
                        HomeContent { state }
                    }
                    HomeFooterBar { state }
                    if props.render_menu {
                        ContextMenu { state }
                    }
                    if props.render_modal && !in_settings_cockpit {
                        ModalOverlay { state }
                    }
                }
            }
        }

        let props = HarnessProps {
            init: Arc::new(Mutex::new(Some(state))),
            render_menu,
            render_modal,
        };
        let mut dom = VirtualDom::new_with_props(Harness, props);
        dom.rebuild_in_place();
    }

    #[derive(Default)]
    pub(super) struct MutationAttrCollector {
        pub(super) classes: Vec<String>,
        pub(super) templates: Vec<String>,
        pub(super) texts: Vec<String>,
        pub(super) data_acts: Vec<String>,
        pub(super) event_listeners: Vec<(&'static str, dioxus::dioxus_core::ElementId)>,
        pub(super) act_element_ids: std::collections::HashMap<String, dioxus::dioxus_core::ElementId>,
        pub(super) last_template_acts: std::collections::HashMap<Vec<u8>, String>,
    }

    impl dioxus::dioxus_core::WriteMutations for MutationAttrCollector {
        fn append_children(&mut self, _id: dioxus::dioxus_core::ElementId, _m: usize) {}
        fn assign_node_id(&mut self, path: &'static [u8], id: dioxus::dioxus_core::ElementId) {
            if let Some(act) = self.last_template_acts.get(path) {
                self.act_element_ids.insert(act.clone(), id);
            }
        }
        fn create_placeholder(&mut self, _id: dioxus::dioxus_core::ElementId) {}
        fn create_text_node(&mut self, value: &str, _id: dioxus::dioxus_core::ElementId) {
            self.texts.push(value.to_string());
        }
        fn load_template(&mut self, template: dioxus::dioxus_core::Template, index: usize, id: dioxus::dioxus_core::ElementId) {
            self.last_template_acts.clear();
            if let Some(root) = template.roots.get(index) {
                let mut path = Vec::new();
                self.collect_template_node(root, &mut path);
                if let Some(act) = self.last_template_acts.get(&path) {
                    self.act_element_ids.insert(act.clone(), id);
                }
            }
        }
        fn replace_node_with(&mut self, _id: dioxus::dioxus_core::ElementId, _m: usize) {}
        fn replace_placeholder_with_nodes(&mut self, _path: &'static [u8], _m: usize) {}
        fn insert_nodes_after(&mut self, _id: dioxus::dioxus_core::ElementId, _m: usize) {}
        fn insert_nodes_before(&mut self, _id: dioxus::dioxus_core::ElementId, _m: usize) {}
        fn set_attribute(
            &mut self,
            name: &'static str,
            _ns: Option<&'static str>,
            value: &dioxus::dioxus_core::AttributeValue,
            id: dioxus::dioxus_core::ElementId,
        ) {
            if let dioxus::dioxus_core::AttributeValue::Text(text) = value {
                if name == "class" {
                    self.classes.push(text.clone());
                } else if name == "data-act" {
                    self.data_acts.push(text.clone());
                    self.act_element_ids.insert(text.clone(), id);
                }
            }
        }
        fn set_node_text(&mut self, value: &str, _id: dioxus::dioxus_core::ElementId) {
            self.texts.push(value.to_string());
        }
        fn create_event_listener(&mut self, name: &'static str, id: dioxus::dioxus_core::ElementId) {
            self.event_listeners.push((name, id));
        }
        fn remove_event_listener(&mut self, _name: &'static str, _id: dioxus::dioxus_core::ElementId) {}
        fn remove_node(&mut self, _id: dioxus::dioxus_core::ElementId) {}
        fn push_root(&mut self, _id: dioxus::dioxus_core::ElementId) {}
    }

    impl MutationAttrCollector {
        pub(super) fn collect_template_node(&mut self, node: &dioxus::dioxus_core::TemplateNode, path: &mut Vec<u8>) {
            match node {
                dioxus::dioxus_core::TemplateNode::Element { attrs, children, .. } => {
                    for attr in *attrs {
                        if let dioxus::dioxus_core::TemplateAttribute::Static { name, value, .. } = attr {
                            if *name == "class" {
                                self.templates.push((*value).to_string());
                            } else if *name == "data-act" {
                                self.data_acts.push((*value).to_string());
                                self.last_template_acts.insert(path.clone(), (*value).to_string());
                            }
                        }
                    }
                    for (idx, child) in children.iter().enumerate() {
                        path.push(idx as u8);
                        self.collect_template_node(child, path);
                        path.pop();
                    }
                }
                dioxus::dioxus_core::TemplateNode::Text { text } => {
                    self.texts.push((*text).to_string());
                }
                _ => {}
            }
        }

        pub(super) fn has_class(&self, needle: &str) -> bool {
            self.classes
                .iter()
                .chain(self.templates.iter())
                .any(|cls| cls.split_whitespace().any(|tok| tok == needle))
        }

        pub(super) fn has_text(&self, needle: &str) -> bool {
            self.texts.iter().any(|t| t.contains(needle))
        }

        pub(super) fn has_data_act(&self, needle: &str) -> bool {
            self.data_acts.iter().any(|a| a == needle)
        }
    }

pub(super)     fn render_and_collect_classes(
        state: MatteUiState,
        render_menu: bool,
        render_modal: bool,
    ) -> MutationAttrCollector {
        #[component]
        fn MotionHarness(props: HarnessProps) -> Element {
            let state = use_signal(move || {
                props
                    .init
                    .lock()
                    .unwrap()
                    .take()
                    .expect("motion harness state initialized once")
            });
            let s = state.read();
            let root_classes = s.root_classes();
            let home_class = s.home_page_class();
            let in_settings_cockpit = s.modal == ModalKind::Settings;
            let toast_visible = s.toast_visible;
            let toast_serial = s.toast_serial;
            drop(s);
            rsx! {
                div {
                    id: "piulink-demo",
                    class: "{root_classes}",
                    main {
                        id: "p-home",
                        class: "{home_class}",
                        if in_settings_cockpit {
                            InWindowSettingsCockpit { state }
                        } else {
                            HomeContent { state }
                        }
                        HomeFooterBar { state }
                    }
                    if props.render_menu {
                        ContextMenu { state }
                    }
                    if props.render_modal && !in_settings_cockpit {
                        ModalOverlay { state }
                    }
                    div {
                        key: "toast-{toast_serial}",
                        id: "p-toast",
                        class: if toast_visible { "is-visible pl-toast" } else { "" },
                    }
                }
            }
        }

        let props = HarnessProps {
            init: Arc::new(Mutex::new(Some(state))),
            render_menu,
            render_modal,
        };
        let mut dom = VirtualDom::new_with_props(MotionHarness, props);
        let mut collector = MutationAttrCollector::default();
        dom.rebuild(&mut collector);
        collector
    }
