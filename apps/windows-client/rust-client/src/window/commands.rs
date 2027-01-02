use super::*;

impl Window {
    pub(super) unsafe fn command(&mut self, id: u16, notification: u16) {
        if self.closing || self.history_open {
            return;
        }
        if self.history_request.is_some() && !self.is_busy() {
            return;
        }
        if id == CANCEL || (id == IDCANCEL as u16 && self.connection_banner) {
            if self.is_busy() {
                self.cancel_jobs();
                self.sync_worker_ui();
                self.status("正在取消…");
            }
            return;
        }
        if self.is_busy() {
            let stream_navigation = self.stream.is_some()
                && notification == BN_CLICKED as u16
                && matches!(id, HOME | SETTINGS);
            let stream_settings = self.can_apply_running_settings()
                && ((notification == BN_CLICKED as u16
                    && (matches!(id, SAVE_SETTINGS | ADVANCED_PROFILE | MORE_RESOLUTIONS)
                        || preset_index(id).is_some()))
                    || (notification == EN_CHANGE as u16
                        && matches!(id, RESOLUTION_FIELD | FPS_FIELD)));
            if !stream_navigation && !stream_settings {
                return;
            }
        }
        if notification == EN_CHANGE as u16 && matches!(id, RESOLUTION_FIELD | FPS_FIELD) {
            self.controls.redraw_presets();
            return;
        }
        if notification == BN_CLICKED as u16 {
            if let Some(slot) = id
                .checked_sub(RECENT_DEVICE_FIRST)
                .map(usize::from)
                .filter(|&slot| slot < RECENT_DEVICE_COUNT)
            {
                self.connect_recent_device(slot);
                return;
            }
            if let Some((resolution, index)) = preset_index(id) {
                let (target, value) = if resolution {
                    (self.controls.resolution, RESOLUTION_PRESETS[index].1)
                } else {
                    (self.controls.fps, FPS_PRESETS[index])
                };
                set_text(target, value);
                self.controls.redraw_presets();
                return;
            }
            if id == MORE_RESOLUTIONS {
                let mut anchor = RECT::default();
                GetWindowRect(self.controls.more_resolutions, &mut anchor);
                let current = get_text(self.controls.resolution);
                let current_trimmed = current.trim();
                let active = ALL_RESOLUTION_SPECS
                    .iter()
                    .position(|&(_, spec)| spec.eq_ignore_ascii_case(current_trimmed));
                let items: Vec<String> = ALL_RESOLUTION_SPECS
                    .iter()
                    .map(|&(label, _)| label.to_owned())
                    .collect();
                if let Some(chosen) = crate::window_style::popovers::open_popover_menu(
                    self.root,
                    anchor,
                    &items,
                    active,
                    self.appearance.dark(),
                ) {
                    set_text(self.controls.resolution, ALL_RESOLUTION_SPECS[chosen].1);
                    self.controls.redraw_presets();
                }
                return;
            }
        }
        match (id, notification as u32) {
            (DEVICES, LBN_SELCHANGE) => {
                self.device_changed();
                if self.page == Page::Add {
                    self.show_page(Page::Home, self.controls.devices);
                }
            }
            (DEVICES, LBN_DBLCLK) | (STREAM, BN_CLICKED) => self.enter_desktop(),
            (APPLICATIONS, LBN_SELCHANGE) => self.refresh_app_actions(),
            (APPLICATIONS, LBN_DBLCLK) | (SELECTED_APP, BN_CLICKED) => self.start_stream(),
            (HOME, BN_CLICKED) => self.show_page(Page::Home, self.controls.home),
            (CONNECTION_HISTORY, BN_CLICKED) => self.queue_history(HistoryRequest::Global),
            (SETTINGS, BN_CLICKED) => self.show_page(Page::Settings, self.controls.settings),
            (COPY_LOCAL_INVITE, BN_CLICKED) => self.copy_local_invite_clicked(),
            (SHOW_LOCAL_QR, BN_CLICKED) => self.show_local_qr_clicked(),
            (HOST, BN_CLICKED) => self.host_button_clicked(),
            (ADD, BN_CLICKED) => {
                self.editing_device = None;
                set_text(self.controls.add_name, "");
                set_text(self.controls.add_address, "");
                self.show_page(Page::Add, self.controls.add_name);
            }
            (EDIT_DEVICE, BN_CLICKED) => {
                let Some(device) = self.selected() else {
                    self.status("请先选择一台电脑。");
                    return;
                };
                set_text(self.controls.add_name, &device.name);
                set_text(self.controls.add_address, &device.address);
                self.editing_device = device.id.clone();
                self.show_page(Page::Add, self.controls.add_name);
            }
            (DEVICE_ROUTES, BN_CLICKED) => self.open_device_routes(),
            (DEVICE_SSH, BN_CLICKED) => self.open_ssh(),
            (IMPORT_QR, BN_CLICKED) if self.page == Page::Add && self.editing_device.is_none() => {
                self.import_qr();
            }
            (LOAD, BN_CLICKED) => self.start(Action::LoadDevices, "正在刷新已保存的电脑…"),
            (DISCOVER, BN_CLICKED) => self.start(Action::Discover, "正在局域网搜索 PiuLink Host…"),
            (SAVE, BN_CLICKED) => {
                let name = get_text(self.controls.add_name).trim().to_owned();
                let address = get_text(self.controls.add_address).trim().to_owned();
                if name.is_empty() || address.is_empty() || address.contains(['\r', '\n']) {
                    self.status("请输入设备名称和地址或邀请链接。");
                    return;
                }
                let action = match self.editing_device.clone() {
                    Some(id) => Action::Edit(id, name, address),
                    None => Action::Save(name, address),
                };
                self.start(action, "正在保存电脑…");
            }
            (REMOVE, BN_CLICKED) => {
                let Some(id) = self.editing_device.clone() else {
                    self.status("这台电脑还没有保存。");
                    return;
                };
                let name = self.selected().map_or("", |device| device.name.as_str());
                if confirm(self.root, &format!("从本机设备列表删除“{name}”？")) {
                    self.start(Action::Remove(id), "正在删除本机设备记录…");
                }
            }
            (APPS_ALL, BN_CLICKED) => self.set_app_view(AppView::All),
            (APPS_RECENT, BN_CLICKED) => self.set_app_view(AppView::Recent),
            (APPS_FAVORITES, BN_CLICKED) => self.set_app_view(AppView::Favorites),
            (APP_FAVORITE, BN_CLICKED) => self.toggle_app_favorite(),
            (APPS_SEARCH, EN_CHANGE) => {
                self.refresh_app_rows();
                self.layout();
            }
            (LOAD_APPS, BN_CLICKED) => self.with_target(Action::Apps, "正在读取远程应用…"),
            (LOAD_DISPLAYS, BN_CLICKED) => {
                self.with_target(Action::Displays, "正在读取远端显示器…")
            }
            (WAKE, BN_CLICKED) => self.with_target(Action::Wake, "正在发送唤醒请求…"),
            (QUIT_REMOTE, BN_CLICKED) => {
                if self.selected().is_some()
                    && confirm(
                        self.root,
                        "结束远端当前运行的串流应用？请先保存远端的工作。",
                    )
                {
                    self.with_target(Action::Quit, "正在结束远端应用…");
                }
            }
            (FILE_TRANSFER, BN_CLICKED) => self.file_menu(),
            (SAVE_SETTINGS, BN_CLICKED) if self.stream.is_some() => self.apply_running_settings(),
            (SAVE_SETTINGS, BN_CLICKED) => {
                let Some(id) = self.selected().and_then(|device| device.id.clone()) else {
                    self.status("请先保存这台电脑。");
                    return;
                };
                match self.stream_settings() {
                    Ok((settings, display)) => {
                        self.start(
                            Action::Configure(id, settings, display),
                            "正在保存该设备的连接设置…",
                        );
                    }
                    Err(message) => self.status(&message),
                }
            }
            (ADVANCED_PROFILE, BN_CLICKED) => {
                if self.selected().is_none() {
                    self.status("请先选择一台电脑。");
                } else if let Some(extras) =
                    crate::settings::edit_profile(self.root, &self.profile_extras)
                {
                    self.profile_extras = extras;
                    self.status(if self.stream.is_some() {
                        "点击「应用并重连」将高级设置应用到当前连接。"
                    } else {
                        "高级设置已应用到本次连接，点击「保存设置」可保留。"
                    });
                }
                if self.stream.is_some() {
                    PostMessageW(self.root, COMPLETE, 0, 0);
                }
            }
            (KEY_MAPPINGS, BN_CLICKED) => match crate::stream::edit_key_mappings() {
                Ok(_) => self.status("已打开按键映射。"),
                Err(error) => self.status(&error),
            },
            (COMPATIBILITY, BN_CLICKED) => {
                if let Err(error) = crate::settings::open(self.root, &self.executable) {
                    self.status(&error);
                }
                self.poll_local_host();
            }
            _ => {}
        }
    }

    pub(super) unsafe fn open_local_access(&mut self) {
        if let Err(message) = crate::settings::open_local_access(self.root, &self.executable) {
            self.status(&message);
        }
        self.poll_local_host();
    }

    pub(super) unsafe fn open_device_routes(&mut self) {
        let Some(profile) = self.selected().and_then(|device| device.id.clone()) else {
            self.status("请先保存这台电脑，再添加备用线路。");
            return;
        };
        match settings::edit_routes(self.root, &self.executable, &profile) {
            Ok(Some(device)) => {
                if let Some(saved) = self.saved.iter_mut().find(|saved| saved.id == device.id) {
                    *saved = device;
                }
                self.rebuild_devices(Some(&profile));
                self.status("已切换当前连接线路。");
            }
            Ok(None) => {}
            Err(error) => self.status(&error),
        }
    }

    pub(super) unsafe fn open_ssh(&self) {
        let Some(profile) = self.selected().and_then(|device| device.id.as_deref()) else {
            self.status("请先保存这台电脑，再设置 SSH。");
            return;
        };
        if let Err(message) = settings::open_device_ssh(self.root, &self.executable, profile) {
            self.status(&message);
        }
    }

    pub(super) unsafe fn with_target(&mut self, action: impl FnOnce(String) -> Action, message: &str) {
        if let Some(device) = self.selected() {
            self.start(action(device.target().to_owned()), message);
        } else {
            self.status("请先选择一台电脑。");
        }
    }

    pub(super) unsafe fn selected(&self) -> Option<&Device> {
        selected(self.controls.devices, LB_GETCURSEL).and_then(|index| self.visible.get(index))
    }

    pub(super) unsafe fn is_device_online(&self, device: &Device) -> bool {
        device.id.is_none()
            || self
                .discovered
                .iter()
                .any(|found| found.address.eq_ignore_ascii_case(&device.address))
            || self
                .stream
                .as_ref()
                .is_some_and(|stream| stream.matches_profile(Some(device.target())))
            || (self
                .selected()
                .is_some_and(|current| current.target() == device.target())
                && (self.apps.is_some() || !self.displays.is_empty()))
    }

    pub(super) unsafe fn rebuild_devices(&mut self, select_target: Option<&str>) {
        self.rebuild_device_list(select_target);
        self.device_changed();
    }

    pub(super) unsafe fn rebuild_device_list(&mut self, select_target: Option<&str>) {
        self.visible.clone_from(&self.saved);
        history::sort_devices(&mut self.visible);
        for found in &self.discovered {
            if !self
                .visible
                .iter()
                .any(|device| device.address.eq_ignore_ascii_case(&found.address))
            {
                self.visible.push(found.clone());
            }
        }
        reset(self.controls.devices, LB_RESETCONTENT);
        for device in &self.visible {
            append(
                self.controls.devices,
                LB_ADDSTRING,
                &format!("{}    {}", device.name, device.address),
            );
        }
        if !self.visible.is_empty() {
            let index = select_target
                .and_then(|target| {
                    self.visible
                        .iter()
                        .position(|device| device.target() == target)
                })
                .unwrap_or(0);
            SendMessageW(self.controls.devices, LB_SETCURSEL, index, 0);
        }
        self.refresh_recent_devices();
    }

    pub(super) unsafe fn device_changed(&mut self) {
        let device = self.selected().cloned();
        self.apps = None;
        self.app_catalog_host = None;
        self.app_rows.clear();
        set_text(self.controls.app_search, "");
        self.displays.clear();
        self.display_choice = device.as_ref().and_then(|device| device.display_id.clone());
        self.refresh_app_rows();
        self.rebuild_display_options();
        set_text(
            self.controls.selected,
            &device
                .as_ref()
                .map(|device| device.name.clone())
                .unwrap_or_else(|| "添加一台电脑".into()),
        );
        let details = device
            .as_ref()
            .map(|device| safe_address(&device.address))
            .unwrap_or("通过局域网发现电脑，或粘贴对方发来的连接码");
        set_text(self.controls.selected_detail, details);
        let profile_id = device
            .as_ref()
            .and_then(|device| device.id.as_deref())
            .and_then(|id| id.parse::<Uuid>().ok());
        let mut settings = device
            .and_then(|device| device.stream_settings)
            .unwrap_or_else(crate::devices::load_default_stream_settings);
        if let Some(profile_id) = profile_id {
            if let Some(player_mode) = crate::devices::sync_player_display_mode(profile_id) {
                settings.display_mode = player_mode.clone();
                if let Some(saved) = self
                    .saved
                    .iter_mut()
                    .find(|d| d.id.as_deref() == Some(&profile_id.to_string()))
                {
                    if let Some(ref mut stgs) = saved.stream_settings {
                        stgs.display_mode = player_mode.clone();
                    }
                }
                if let Some(visible) = self
                    .visible
                    .iter_mut()
                    .find(|d| d.id.as_deref() == Some(&profile_id.to_string()))
                {
                    if let Some(ref mut stgs) = visible.stream_settings {
                        stgs.display_mode = player_mode;
                    }
                }
            }
            if let Some(hud_mode) = crate::devices::sync_player_hud_mode(profile_id) {
                settings.extras.set_hud_mode(&hud_mode);
                if let Some(saved) = self
                    .saved
                    .iter_mut()
                    .find(|d| d.id.as_deref() == Some(&profile_id.to_string()))
                {
                    if let Some(ref mut stgs) = saved.stream_settings {
                        stgs.extras.set_hud_mode(&hud_mode);
                    }
                }
                if let Some(visible) = self
                    .visible
                    .iter_mut()
                    .find(|d| d.id.as_deref() == Some(&profile_id.to_string()))
                {
                    if let Some(ref mut stgs) = visible.stream_settings {
                        stgs.extras.set_hud_mode(&hud_mode);
                    }
                }
            }
        }
        self.populate_settings(&settings);
        self.layout();
        InvalidateRect(self.controls.devices, null(), 0);
        InvalidateRect(self.controls.stream, null(), 0);
    }

    /// Pulls HUD (and other player-persisted) preferences back into the legacy
    /// native window after a stream ends, scoped to the stream's bound target
    /// so unrelated background errors or switching selection cannot corrupt state.
    pub(super) unsafe fn sync_player_preferences_after_stream(&mut self, stream_target: &str) {
        let selected_matches = self
            .selected()
            .is_some_and(|device| device.target() == stream_target);
        if let Ok(profile_id) = stream_target.parse::<Uuid>() {
            let display_mode = crate::devices::sync_player_display_mode(profile_id);
            let hud_mode = crate::devices::sync_player_hud_mode(profile_id);
            if display_mode.is_none() && hud_mode.is_none() {
                return;
            }
            let id = profile_id.to_string();
            for entry in self.saved.iter_mut().chain(self.visible.iter_mut()) {
                if entry.id.as_deref() == Some(id.as_str()) {
                    if let Some(ref mut stgs) = entry.stream_settings {
                        if let Some(ref dm) = display_mode {
                            stgs.display_mode = dm.clone();
                        }
                        if let Some(ref hm) = hud_mode {
                            stgs.extras.set_hud_mode(hm);
                        }
                    }
                }
            }
            if selected_matches {
                if let Some(ref hm) = hud_mode {
                    self.profile_extras.set_hud_mode(hm);
                }
                if let Some(ref dm) = display_mode {
                    choose(
                        self.controls.mode,
                        choice(dm, &["fullscreen", "windowed", "borderless"]),
                    );
                }
            }
        } else if selected_matches {
            let defaults = crate::devices::load_default_stream_settings();
            let hud_mode = defaults.extras.effective_hud_mode();
            if self.profile_extras.effective_hud_mode() != hud_mode {
                self.profile_extras.last_active_hud_mode =
                    defaults.extras.last_active_hud_mode.clone();
                self.profile_extras.set_hud_mode(hud_mode);
            }
        }
    }

    pub(super) unsafe fn populate_settings(&mut self, settings: &StreamSettings) {
        self.profile_extras = settings.extras.clone();
        let controls = &self.controls;
        set_text(controls.resolution, &settings.resolution);
        set_text(controls.fps, &settings.frames_per_second.to_string());
        set_text(controls.bitrate, &settings.bitrate_kbps.to_string());
        controls.redraw_presets();
        choose(
            controls.rate,
            if !settings.auto_bitrate {
                0
            } else {
                choice(
                    &settings.auto_bitrate_preference,
                    &["balanced", "stable", "quality"],
                ) + 1
            },
        );
        choose(
            controls.codec,
            choice(&settings.video_codec, &["auto", "H.264", "HEVC", "AV1"]),
        );
        choose(
            controls.mode,
            choice(
                &settings.display_mode,
                &["fullscreen", "windowed", "borderless"],
            ),
        );
        choose(
            controls.audio,
            choice(
                &settings.audio_configuration,
                &["stereo", "5.1-surround", "7.1-surround"],
            ),
        );
        check(controls.hdr, settings.enable_hdr);
        check(controls.desktop_mouse, settings.desktop_mouse_mode);
        check(controls.play_audio_on_host, settings.play_audio_on_host);
        check(controls.vsync, settings.enable_vsync);
        check(controls.share_clipboard, settings.share_clipboard);
        check(controls.privacy, false);
    }

    pub(super) unsafe fn enter_desktop(&mut self) {
        self.enter_desktop_via(None);
    }

    pub(super) unsafe fn enter_desktop_via(&mut self, route_id: Option<Uuid>) {
        if self.selected().is_none() {
            self.show_page(Page::Add, self.controls.add_name);
            return;
        }
        let privacy = checked(self.controls.privacy);
        let Some(apps) = &self.apps else {
            self.launch_app_via(
                Application {
                    id: None,
                    name: "Desktop".into(),
                },
                route_id,
                privacy,
            );
            return;
        };
        let desktop = apps.iter().find(|app| {
            app.name.eq_ignore_ascii_case("Desktop")
                || matches!(app.name.as_str(), "桌面" | "远程桌面")
        });
        if let Some(app) = desktop.cloned() {
            self.launch_app_via(app, route_id, privacy);
        } else {
            self.set_app_view(AppView::All);
            self.status("主机没有发布桌面，请在下方选择一个应用后连接。");
            windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(self.controls.apps);
        }
    }

    pub(super) unsafe fn start_stream(&mut self) {
        let app =
            selected(self.controls.apps, LB_GETCURSEL).and_then(|index| self.app_rows.get(index));
        let Some(app) = app.cloned() else {
            self.status("请先读取并选择要连接的远程应用。");
            return;
        };
        self.launch_app(app);
    }

    pub(super) unsafe fn launch_app(&mut self, app: Application) {
        self.launch_app_via(app, None, checked(self.controls.privacy));
    }

    pub(super) unsafe fn launch_app_via(&mut self, app: Application, route_id: Option<Uuid>, privacy: bool) {
        let Some(device) = self.selected() else {
            self.status("请先选择一台电脑。");
            return;
        };
        let (settings, display) = match self.stream_settings() {
            Ok(values) => values,
            Err(message) => {
                self.status(&message);
                return;
            }
        };
        self.begin_stream(
            StreamDestination {
                target: device.target().to_owned(),
                app,
                privacy,
                route_id,
            },
            settings,
            display,
            None,
        );
    }

    pub(super) unsafe fn stream_settings(&self) -> Result<(StreamSettings, Option<String>), String> {
        self.profile_extras.validate()?;
        let controls = &self.controls;
        let fps = get_text(controls.fps);
        let bitrate = get_text(controls.bitrate);
        let (Ok(fps), Ok(bitrate)) = (fps.trim().parse::<u16>(), bitrate.trim().parse::<u32>())
        else {
            return Err("请输入有效的整数帧率和码率。".into());
        };
        let rate = selected(controls.rate, CB_GETCURSEL).unwrap_or(1);
        let settings = StreamSettings {
            resolution: get_text(controls.resolution).trim().to_owned(),
            frames_per_second: fps,
            bitrate_kbps: bitrate,
            auto_bitrate: rate != 0,
            auto_bitrate_preference: ["balanced", "balanced", "stable", "quality"][rate.min(3)]
                .into(),
            video_codec: combo_value(controls.codec, &["auto", "H.264", "HEVC", "AV1"]),
            display_mode: combo_value(controls.mode, &["fullscreen", "windowed", "borderless"]),
            audio_configuration: combo_value(
                controls.audio,
                &["stereo", "5.1-surround", "7.1-surround"],
            ),
            enable_hdr: checked(controls.hdr),
            desktop_mouse_mode: checked(controls.desktop_mouse),
            play_audio_on_host: checked(controls.play_audio_on_host),
            enable_vsync: checked(controls.vsync),
            share_clipboard: checked(controls.share_clipboard),
            display_uninitialized: false,
            extras: self.profile_extras.clone(),
            ..StreamSettings::default()
        };
        Ok((settings, self.selected_display()))
    }
}
