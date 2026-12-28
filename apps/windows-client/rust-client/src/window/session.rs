use super::*;

impl Window {
    pub(super) unsafe fn new(
        root: HWND,
        executable: PathBuf,
        brushes: Rc<RefCell<Brushes>>,
        appearance: Appearance,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        let installed = settings::local_host_installed(&executable);
        let computer_name = std::env::var("COMPUTERNAME")
            .ok()
            .map(|n| field_text(&n, 36))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "这台电脑".to_owned());
        Self {
            root,
            executable,
            computer_name,
            controls: Controls::new(root),
            fonts: Fonts::new(GetDpiForWindow(root).max(96) as i32),
            brushes,
            appearance,
            page: Page::Home,
            rail_pill_y: Spring::new(page_rail_y(Page::Home)),
            rail_pill_alpha: Spring::new(1.0),
            anim_clock: FrameClock::new(),
            local_host: LocalHostSummary {
                installed,
                ..LocalHostSummary::default()
            },
            local_host_polling: false,
            local_invite_busy: false,
            copied_feedback: false,
            editing_device: None,
            file_receiver: None,
            saved: Vec::new(),
            discovered: Vec::new(),
            visible: Vec::new(),
            recent_targets: Vec::new(),
            apps: None,
            app_catalog_host: None,
            app_rows: Vec::new(),
            app_view: AppView::default(),
            displays: Vec::new(),
            display_choice: None,
            profile_extras: crate::profile_settings::StreamExtras::default(),
            sender,
            receiver,
            cancel: None,
            stream: None,
            connection_banner: false,
            connection_tick: 0,
            animate_connection: presentation::animations_enabled(),
            reconfigure: None,
            history_request: None,
            history_open: false,
            closing: false,
            prompt_open: false,
        }
    }

    pub(super) unsafe fn poll_local_host(&mut self) {
        if self.local_host_polling || self.closing || !settings::local_host_installed(&self.executable) {
            return;
        }
        self.local_host_polling = true;
        let exe = self.executable.clone();
        let sender = self.sender.clone();
        let hwnd = self.root as usize;
        thread::spawn(move || {
            let stop = AtomicBool::new(false);
            let summary = settings::query_local_access_summary(&exe, &stop);
            if sender.send(WorkerMessage::LocalHostState(summary)).is_ok() {
                PostMessageW(hwnd as HWND, COMPLETE, 0, 0);
            }
        });
    }

    pub(super) unsafe fn copy_to_clipboard(&self, text: &str) -> bool {
        let seq = GetClipboardSequenceNumber();
        crate::clipboard::exchange(self.root, Some(seq), Some(text)).is_some_and(|s| s.applied)
    }

    pub(super) unsafe fn sync_local_host_controls(&self) {
        let frame = Layout::read(self.root, self.fonts.dpi);
        let wide_card = frame.home_left_bento().w >= 290;
        let copy_label = if self.copied_feedback {
            "✓ 已复制"
        } else if self.local_invite_busy {
            "生成中…"
        } else if wide_card {
            "复制连接码"
        } else {
            "复制码"
        };
        if get_text(self.controls.copy_local_invite) != copy_label {
            set_text(self.controls.copy_local_invite, copy_label);
        }
        let qr_label = if wide_card { "二维码" } else { "扫码" };
        if get_text(self.controls.show_local_qr) != qr_label {
            set_text(self.controls.show_local_qr, qr_label);
        }
        let host_label = if self.local_host.approval_id.is_some() {
            "允许请求"
        } else if wide_card {
            "被控管理"
        } else {
            "管理"
        };
        if get_text(self.controls.host) != host_label {
            set_text(self.controls.host, host_label);
        }
        set_enabled(
            self.controls.copy_local_invite,
            !self.is_busy() && !self.local_invite_busy,
        );
        set_enabled(
            self.controls.show_local_qr,
            !self.is_busy() && !self.local_invite_busy,
        );
    }

    pub(super) unsafe fn copy_local_invite_clicked(&mut self) {
        if self.local_invite_busy {
            return;
        }
        if let Some(link) = self.local_host.link.as_ref().map(|s| (**s).clone()) {
            if self.copy_to_clipboard(&link) {
                self.copied_feedback = true;
                SetTimer(self.root, COPY_FEEDBACK_TIMER, 2200, None);
                self.sync_local_host_controls();
                self.status("已复制本机连接码，发给对方粘贴即可远程连接。");
            } else {
                self.status("剪贴板暂不可用，请重试。");
            }
            return;
        }
        if !settings::local_host_installed(&self.executable) {
            self.status("当前未检测到已安装的本机接收组件（安装完整整合版即可被远控）。");
            return;
        }
        if !self.local_host.ready {
            self.open_host("--silent");
        }
        self.local_invite_busy = true;
        self.sync_local_host_controls();
        self.status("正在准备并复制本机连接码…");
        let exe = self.executable.clone();
        let sender = self.sender.clone();
        let hwnd = self.root as usize;
        thread::spawn(move || {
            let stop = AtomicBool::new(false);
            let result = settings::enable_local_invite(&exe, &stop);
            if sender
                .send(WorkerMessage::LocalInviteAction {
                    show_qr: false,
                    result,
                })
                .is_ok()
            {
                PostMessageW(hwnd as HWND, COMPLETE, 0, 0);
            }
        });
    }

    pub(super) unsafe fn show_local_qr_clicked(&mut self) {
        if self.local_invite_busy {
            return;
        }
        if let Some(link) = self.local_host.link.as_ref().map(|s| (**s).clone()) {
            let copied = style::popovers::show_qr_sheet(
                self.root,
                &self.computer_name,
                &link,
                self.appearance.dark(),
            );
            if copied {
                self.status("已复制本机连接码，发给对方粘贴即可远程连接。");
            }
            return;
        }
        if !settings::local_host_installed(&self.executable) {
            self.status("当前未检测到已安装的本机接收组件（安装完整整合版即可出示本机二维码）。");
            return;
        }
        if !self.local_host.ready {
            self.open_host("--silent");
        }
        self.local_invite_busy = true;
        self.sync_local_host_controls();
        self.status("正在生成本机连接二维码…");
        let exe = self.executable.clone();
        let sender = self.sender.clone();
        let hwnd = self.root as usize;
        thread::spawn(move || {
            let stop = AtomicBool::new(false);
            let result = settings::enable_local_invite(&exe, &stop);
            if sender
                .send(WorkerMessage::LocalInviteAction {
                    show_qr: true,
                    result,
                })
                .is_ok()
            {
                PostMessageW(hwnd as HWND, COMPLETE, 0, 0);
            }
        });
    }

    pub(super) unsafe fn host_button_clicked(&mut self) {
        if let Some(approval_id) = self.local_host.approval_id {
            let label = self
                .local_host
                .approval_label
                .as_deref()
                .map(|l| field_text(l, 100))
                .unwrap_or_else(|| "远端设备".to_owned());
            if confirm_connection(
                self.root,
                "允许远控连接请求",
                &format!("{label}\n\n确认是本人或可信设备发起的远程控制请求？"),
                "允许连接",
            ) {
                self.local_invite_busy = true;
                self.sync_local_host_controls();
                let exe = self.executable.clone();
                let sender = self.sender.clone();
                let hwnd = self.root as usize;
                thread::spawn(move || {
                    let stop = AtomicBool::new(false);
                    let result = settings::approve_local_request(&exe, approval_id, &stop);
                    if sender.send(WorkerMessage::LocalApproved(result)).is_ok() {
                        PostMessageW(hwnd as HWND, COMPLETE, 0, 0);
                    }
                });
            }
            return;
        }
        self.open_local_access();
    }

    pub(super) unsafe fn tick_ui_springs(&mut self) {
        let dt = self.anim_clock.dt();
        let y_mov = self.rail_pill_y.step(dt, 440.0, 30.0);
        let a_mov = self.rail_pill_alpha.step(dt, 420.0, 28.0);
        let frame = Layout::read(self.root, self.fonts.dpi);
        let rail_band = Bounds::new(12, 72, frame.rail - 24, 92).rect(frame.dpi);
        RedrawWindow(
            self.root,
            &rail_band,
            null_mut(),
            RDW_INVALIDATE | RDW_ALLCHILDREN,
        );
        if !y_mov && !a_mov {
            KillTimer(self.root, UI_ANIM_TIMER);
        }
    }

    pub(super) unsafe fn layout(&mut self) {
        let dpi = GetDpiForWindow(self.root).max(96) as i32;
        let frame = Layout::read(self.root, dpi);
        if self.fonts.dpi != dpi {
            let fonts = Fonts::new(dpi);
            self.controls.set_fonts(&fonts);
            self.fonts = fonts;
        } else {
            self.controls.set_fonts(&self.fonts);
        }
        self.controls.layout(
            frame,
            self.page,
            self.editing_device.is_some(),
            self.appearance.layout == SettingsLayout::Presets,
            self.recent_targets.len(),
            self.connection_banner,
        );
        self.sync_local_host_controls();
        RedrawWindow(
            self.root,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ALLCHILDREN,
        );
    }

    pub(super) unsafe fn show_page(&mut self, page: Page, focus: HWND) {
        self.page = page;
        let target_y = page_rail_y(page);
        let target_a = if page == Page::Add { 0.0 } else { 1.0 };
        if IsWindowVisible(self.root) != 0 && presentation::animations_enabled() {
            self.rail_pill_y.set_target(target_y);
            self.rail_pill_alpha.set_target(target_a);
            self.anim_clock.reset();
            SetTimer(self.root, UI_ANIM_TIMER, 8, None);
        } else {
            self.rail_pill_y.snap(target_y);
            self.rail_pill_alpha.snap(target_a);
        }
        if page == Page::Home {
            self.poll_local_host();
        }
        self.layout();
        if !focus.is_null() {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(focus);
        }
    }

    pub(super) unsafe fn open_host(&self, argument: &str) {
        let Some(host) = self.host_executable().filter(|file| file.is_file()) else {
            self.status("这台电脑没有安装接收连接组件。");
            return;
        };
        match std::process::Command::new(&host)
            .current_dir(host.parent().unwrap())
            .arg(argument)
            .spawn()
        {
            Ok(_) => {}
            Err(error) => self.status(&format!("无法打开本机连接设置（{error}）。")),
        }
    }

    pub(super) fn host_executable(&self) -> Option<PathBuf> {
        Some(
            self.executable
                .parent()?
                .parent()?
                .join("PiuLink Host")
                .join("PiuLink.Host.exe"),
        )
    }

    pub(super) unsafe fn status(&self, message: &str) {
        set_text(self.controls.status, message);
        set_text(self.controls.connection_status, message);
    }

    pub(super) unsafe fn start(&mut self, action: Action, message: &str) {
        if self.is_busy() || self.closing {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        self.status(message);
        self.sync_worker_ui();
        let sender = self.sender.clone();
        let window = self.root as usize;
        thread::spawn(move || {
            let input_sender = sender.clone();
            let result = Backend::call_with_status(
                action,
                &cancel,
                move |prompt, answer| {
                    if input_sender
                        .send(WorkerMessage::NeedsInput(prompt, answer))
                        .is_ok()
                    {
                        PostMessageW(window as HWND, COMPLETE, 0, 0);
                    }
                },
                |status| {
                    if sender.send(WorkerMessage::Status(status)).is_ok() {
                        PostMessageW(window as HWND, COMPLETE, 0, 0);
                    }
                },
                |device| {
                    if sender.send(WorkerMessage::DeviceActivity(device)).is_ok() {
                        PostMessageW(window as HWND, COMPLETE, 0, 0);
                    }
                },
            );
            match &result {
                Err(err) => settings::record_event_detail("app.error", err),
                Ok(_) => settings::record_event("app.event"),
            }
            let _ = sender.send(WorkerMessage::Completed(result));
            PostMessageW(window as HWND, COMPLETE, 0, 0);
        });
    }

    pub(super) unsafe fn complete(&mut self, result: Result<Reply, String>) {
        let cancelled = self
            .cancel
            .take()
            .is_some_and(|flag| flag.load(Ordering::Acquire));
        let finished_stream_target = self
            .stream
            .as_ref()
            .map(|stream| stream.target().to_owned());
        let Some(result) = self.finish_stream(cancelled, result) else {
            return;
        };
        if self.closing {
            if !self.is_busy() {
                DestroyWindow(self.root);
            }
            return;
        }
        self.sync_worker_ui();
        if let Some(stream_target) = finished_stream_target {
            if !matches!(&result, Ok(Reply::StreamReadyToReconfigure(_))) {
                self.sync_player_preferences_after_stream(&stream_target);
            }
        }
        let status = match result {
            Ok(Reply::Devices(devices)) => {
                let target = self.selected().map(|device| device.target().to_owned());
                self.saved = devices;
                self.rebuild_devices(target.as_deref());
                format!("已保存 {} 台电脑。", self.saved.len())
            }
            Ok(Reply::Discovered(devices)) => {
                let target = self.selected().map(|device| device.target().to_owned());
                self.discovered = devices;
                self.rebuild_devices(target.as_deref());
                format!("局域网发现 {} 台电脑。", self.discovered.len())
            }
            Ok(Reply::Saved(device)) => {
                let target = device.target().to_owned();
                if let Some(entry) = self.saved.iter_mut().find(|entry| entry.id == device.id) {
                    *entry = device;
                } else {
                    self.saved.push(device);
                }
                self.rebuild_devices(Some(&target));
                self.editing_device = None;
                self.show_page(Page::Home, self.controls.devices);
                "已保存电脑。".into()
            }
            Ok(Reply::Configured(device)) => {
                self.update_configured_device(device);
                "已保存该设备的连接设置。".into()
            }
            Ok(Reply::Removed) => {
                if let Some(id) = self.editing_device.take() {
                    self.saved.retain(|device| device.id.as_ref() != Some(&id));
                }
                self.rebuild_devices(None);
                self.show_page(Page::Home, self.controls.devices);
                "已从本机删除设备记录。".into()
            }
            Ok(Reply::Apps { host_id, items }) => {
                let count = items.len();
                self.app_catalog_host = Some(host_id);
                self.apps = Some(items);
                self.refresh_app_rows();
                self.layout();
                format!("主机发布了 {count} 个应用。")
            }
            Ok(Reply::AppFavoriteSaved { device, favorite }) => {
                self.app_favorite_saved(device);
                if favorite {
                    "已收藏应用。"
                } else {
                    "已取消收藏。"
                }
                .into()
            }
            Ok(Reply::Displays(displays)) => {
                self.update_displays(displays);
                format!("主机报告 {} 块显示器。", self.displays.len())
            }
            Ok(Reply::RemoteUnlock(status)) => match status.as_str() {
                "started" => "已发送解锁指令，正在解锁远程桌面…".into(),
                "already_unlocked" => "远程桌面当前未锁屏。".into(),
                "cooldown" => "操作过于频繁，请 10 秒后重试。".into(),
                "unavailable" => "当前主机会话暂不支持远程解锁。".into(),
                _ => "已发送解锁指令。".into(),
            },
            Ok(Reply::StreamClosed | Reply::StreamReadyToReconfigure(_)) => "已断开串流。".into(),
            Ok(Reply::StreamInterrupted(_)) => "远端串流已中断。".into(),
            Ok(Reply::StreamRouteUnavailable(reason)) => reason,
            Ok(Reply::Woken) => "已发送唤醒请求。".into(),
            Ok(Reply::ClosedRemoteApp) => "远端应用已结束。".into(),
            Ok(Reply::Cancelled) => "已取消。".into(),
            Err(message) => message,
        };
        self.status(&status);
    }

    pub(super) unsafe fn update_displays(&mut self, displays: Vec<Display>) {
        self.display_choice = self.selected_display();
        self.displays = displays;
        self.rebuild_display_options();
    }

    pub(super) unsafe fn selected_display(&self) -> Option<String> {
        let index = selected(self.controls.display, CB_GETCURSEL)?.checked_sub(1)?;
        self.displays
            .get(index)
            .map(|display| display.device_id.clone())
            .or_else(|| self.display_choice.clone())
    }

    pub(super) unsafe fn rebuild_display_options(&self) {
        let display_combo = self.controls.display;
        reset(display_combo, CB_RESETCONTENT);
        append(display_combo, CB_ADDSTRING, "自动选择");
        for display in &self.displays {
            append(display_combo, CB_ADDSTRING, &display.name);
        }
        let selected = match self.display_choice.as_ref() {
            None => 0,
            Some(id) => match self
                .displays
                .iter()
                .position(|display| &display.device_id == id)
            {
                Some(index) => index + 1,
                None => {
                    append(display_combo, CB_ADDSTRING, "上次选择的显示器");
                    self.displays.len() + 1
                }
            },
        };
        choose(display_combo, selected);
    }

    pub(super) unsafe fn update_configured_device(&mut self, device: Device) {
        if self
            .selected()
            .is_some_and(|current| current.id == device.id)
        {
            self.display_choice.clone_from(&device.display_id);
            self.rebuild_display_options();
        }
        if let Some(entry) = self.saved.iter_mut().find(|entry| entry.id == device.id) {
            *entry = device.clone();
        }
        if let Some(entry) = self.visible.iter_mut().find(|entry| entry.id == device.id) {
            *entry = device;
        }
    }
}
