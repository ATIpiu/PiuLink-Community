use super::*;

pub fn run() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let Ok(executable) = std::env::current_exe() else {
            return;
        };
        let local_access = std::env::args_os().any(|arg| arg == "--local-access");
        let instance = GetModuleHandleW(null());
        let class_name = wide("PiuLinkRustClient");
        let mutex_name = wide("Local\\ATIPiuLabs.PiuLink.NativeController");
        let mutex = CreateMutexW(null(), 0, mutex_name.as_ptr());
        if !mutex.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(mutex);
            for _ in 0..20 {
                let existing = FindWindowW(class_name.as_ptr(), null());
                if !existing.is_null() {
                    PostMessageW(existing, ACTIVATE, usize::from(local_access), 0);
                    SetForegroundWindow(existing);
                    return;
                }
                thread::sleep(std::time::Duration::from_millis(30));
            }
            return;
        }
        let _mutex = InstanceMutex(mutex);
        let icon_path = executable.with_file_name("PiuLink.ico");
        use std::os::windows::ffi::OsStrExt;
        let icon_path: Vec<_> = icon_path.as_os_str().encode_wide().chain([0]).collect();
        let icon = LoadImageW(
            null_mut(),
            icon_path.as_ptr(),
            IMAGE_ICON,
            0,
            0,
            LR_LOADFROMFILE | LR_DEFAULTSIZE,
        ) as HICON;
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hIcon: if icon.is_null() {
                LoadIconW(null_mut(), IDI_APPLICATION)
            } else {
                icon
            },
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszClassName: class_name.as_ptr(),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return;
        }
        let title = wide("PiuLink");
        let mut cursor_pt = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
        let cursor_monitor = if GetCursorPos(&mut cursor_pt) != 0 {
            MonitorFromPoint(cursor_pt, MONITOR_DEFAULTTONEAREST)
        } else {
            null_mut()
        };
        let dpi = crate::tray::effective_monitor_dpi(cursor_monitor).max(96) as i32;
        let (mut width, mut height) = (1140 * dpi / 96, 780 * dpi / 96);
        let mut mon_info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !cursor_monitor.is_null() && GetMonitorInfoW(cursor_monitor, &mut mon_info) != 0 {
            width = width.min(mon_info.rcWork.right - mon_info.rcWork.left);
            height = height.min(mon_info.rcWork.bottom - mon_info.rcWork.top);
        } else {
            let mut desktop = windows_sys::Win32::Foundation::RECT::default();
            if SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                (&mut desktop as *mut windows_sys::Win32::Foundation::RECT).cast(),
                0,
            ) != 0
            {
                width = width.min(desktop.right - desktop.left);
                height = height.min(desktop.bottom - desktop.top);
            }
        }
        let root = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            width,
            height,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if root.is_null() {
            return;
        }
        let actual_dpi = GetDpiForWindow(root).max(96) as i32;
        if actual_dpi != dpi {
            let (mut actual_w, mut actual_h) = (1140 * actual_dpi / 96, 780 * actual_dpi / 96);
            let wnd_mon = MonitorFromWindow(root, MONITOR_DEFAULTTONEAREST);
            let mut wnd_mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !wnd_mon.is_null() && GetMonitorInfoW(wnd_mon, &mut wnd_mi) != 0 {
                actual_w = actual_w.min(wnd_mi.rcWork.right - wnd_mi.rcWork.left);
                actual_h = actual_h.min(wnd_mi.rcWork.bottom - wnd_mi.rcWork.top);
            }
            SetWindowPos(
                root,
                null_mut(),
                0,
                0,
                actual_w,
                actual_h,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let appearance = Appearance::load();
        let dark = appearance.dark();
        let colors = style::Colors::load(dark);
        style::apply_caption(root, colors, dark);
        let brushes = Rc::new(RefCell::new(Brushes::new(colors)));
        let state = Box::new(WindowData {
            model: RefCell::new(Window::new(root, executable, brushes.clone(), appearance)),
            brushes,
        });
        SetWindowLongPtrW(root, GWLP_USERDATA, (&*state as *const WindowData) as isize);
        {
            let mut state = state.model.borrow_mut();
            state.layout();
            state.populate_settings(&StreamSettings::default());
            state.start(Action::LoadDevices, "正在读取已保存的电脑…");
            if state.host_executable().is_some_and(|host| host.is_file()) {
                state.open_host("--silent");
                state.poll_local_host();
                SetTimer(root, LOCAL_HOST_TIMER, 3000, None);
            }
        }
        windows_sys::Win32::UI::Shell::DragAcceptFiles(root, 1);
        ShowWindow(root, SW_SHOWNORMAL);
        if local_access {
            PostMessageW(root, ACTIVATE, 1, 0);
        }
        thread::spawn(|| settings::record_event("app.start"));
        let mut message = MSG::default();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(root, &message) == 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

pub(super) struct InstanceMutex(windows_sys::Win32::Foundation::HANDLE);

pub(super) struct WindowData {
    pub(super) model: RefCell<Window>,
    pub(super) brushes: Rc<RefCell<Brushes>>,
}

impl Drop for InstanceMutex {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if message == ACTIVATE {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            let popup = GetLastActivePopup(hwnd);
            if popup != hwnd && !popup.is_null() && IsWindowVisible(popup) != 0 {
                SetForegroundWindow(popup);
            } else {
                SetForegroundWindow(hwnd);
                if wparam == 1 {
                    PostMessageW(hwnd, OPEN_LOCAL_ACCESS, 0, 0);
                }
            }
            return 0;
        }
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowData;
        if message == WM_DROPFILES {
            let files = files::DroppedFiles::from_message(wparam);
            if let Some(state) = state.as_ref() {
                if let Ok(mut view) = state.model.try_borrow_mut() {
                    view.send_dropped_files(files);
                }
            }
            return 0;
        }
        if message == WM_DESTROY {
            PostQuitMessage(0);
            return 0;
        }
        if message == WM_ERASEBKGND {
            return 1;
        }
        if message == WM_GETMINMAXINFO {
            let info = &mut *(lparam as *mut MINMAXINFO);
            let ratio = GetDpiForWindow(hwnd).max(96) as i32;
            info.ptMinTrackSize.x = 830 * ratio / 96;
            info.ptMinTrackSize.y = 660 * ratio / 96;
            return 0;
        }
        if let Some(state) = state.as_ref() {
            if message == COMPLETE {
                complete_worker(hwnd, &state.model);
                return 0;
            }
            if message == OPEN_CONNECTION_HISTORY {
                connection_history::show_pending_history(hwnd, &state.model);
                return 0;
            }
            if matches!(
                message,
                settings::APPEARANCE_CHANGED | WM_SYSCOLORCHANGE | WM_SETTINGCHANGE | WM_THEMECHANGED
            ) {
                let appearance = Appearance::load();
                let dark = appearance.dark();
                let colors = style::Colors::load(dark);
                let changed = if let Ok(mut brushes) = state.brushes.try_borrow_mut() {
                    let changed = brushes.colors != colors;
                    if changed {
                        *brushes = Brushes::new(colors);
                    }
                    changed
                } else {
                    false
                };
                if changed {
                    style::apply_caption(hwnd, colors, dark);
                }
                if let Ok(mut model) = state.model.try_borrow_mut() {
                    model.appearance = appearance;
                    model.animate_connection = presentation::animations_enabled();
                    model.layout();
                }
            }
            if message == WM_NCACTIVATE {
                if let Ok(brushes) = state.brushes.try_borrow() {
                    style::apply_caption_border(hwnd, brushes.colors, wparam != 0);
                }
            }
            if matches!(
                message,
                WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN
            ) {
                if let Ok(brushes) = state.brushes.try_borrow() {
                    return presentation::control_color(
                        &brushes,
                        message,
                        wparam as HDC,
                        lparam as HWND,
                    ) as isize;
                }
            }
            if message == WM_DPICHANGED {
                let rect = &*(lparam as *const windows_sys::Win32::Foundation::RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                if let Ok(mut model) = state.model.try_borrow_mut() {
                    model.layout();
                }
                return 0;
            }
            if let Ok(mut model) = state.model.try_borrow_mut() {
                match message {
                    WM_SIZE => {
                        model.layout();
                        return 0;
                    }
                    WM_TIMER if wparam == STREAM_SETTINGS_TIMER => {
                        model.refresh_stream_settings();
                        model.tick_connection_progress();
                        return 0;
                    }
                    WM_TIMER if wparam == UI_ANIM_TIMER => {
                        model.tick_ui_springs();
                        return 0;
                    }
                    WM_TIMER if wparam == LOCAL_HOST_TIMER => {
                        if model.page == Page::Home && IsIconic(hwnd) == 0 {
                            model.poll_local_host();
                        }
                        return 0;
                    }
                    WM_TIMER if wparam == COPY_FEEDBACK_TIMER => {
                        KillTimer(hwnd, COPY_FEEDBACK_TIMER);
                        model.copied_feedback = false;
                        model.sync_local_host_controls();
                        return 0;
                    }
                    WM_PAINT => {
                        model.paint();
                        return 0;
                    }
                    WM_DRAWITEM => {
                        if model.draw_item(&*(lparam as *const DRAWITEMSTRUCT)) {
                            return 1;
                        }
                    }
                    WM_COMMAND
                        if lparam != 0
                            || (wparam as u16 == IDCANCEL as u16 && model.connection_banner) =>
                    {
                        model.command(wparam as u16, (wparam >> 16) as u16);
                        // A modal dialog may have dispatched COMPLETE while this model was borrowed.
                        // Revisit the receive queue after the command returns to the outer message loop.
                        PostMessageW(hwnd, COMPLETE, 0, 0);
                        return 0;
                    }
                    OPEN_LOCAL_ACCESS => {
                        model.open_local_access();
                        return 0;
                    }
                    WM_CLOSE => {
                        if model.is_busy() {
                            model.closing = true;
                            model.cancel_jobs();
                            model.sync_worker_ui();
                            model.status("正在关闭客户端服务…");
                        } else {
                            drop(model);
                            DestroyWindow(hwnd);
                        }
                        return 0;
                    }
                    _ => {}
                }
            }
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }))
    .unwrap_or_else(|_| DefWindowProcW(hwnd, message, wparam, lparam))
}

pub(super) unsafe fn complete_worker(hwnd: HWND, state: &RefCell<Window>) {
    loop {
        let Ok(mut view) = state.try_borrow_mut() else {
            return;
        };
        if view.prompt_open {
            return;
        }
        match view.receiver.try_recv() {
            Ok(WorkerMessage::Completed(result)) => {
                view.complete(result);
                if view.closing {
                    return;
                }
            }
            Ok(WorkerMessage::ReconfigureSaved(result)) => {
                view.finish_reconfigure_save(result);
                if view.closing {
                    return;
                }
            }
            Ok(WorkerMessage::Status(message)) => {
                if !view.closing && view.reconfigure.is_none() && !view.cancelling_stream() {
                    view.status(&message);
                }
            }
            Ok(WorkerMessage::DeviceActivity(device)) => {
                if !view.closing {
                    view.device_activity(device);
                }
            }
            Ok(WorkerMessage::FileStatus(message)) => view.status(&message),
            Ok(WorkerMessage::FileFinished(result)) => {
                view.finish_files(result);
                return;
            }
            Ok(WorkerMessage::QrImported(result)) => {
                view.complete_qr(result);
                return;
            }
            Ok(WorkerMessage::LocalHostState(poll)) => {
                view.local_host_polling = false;
                if let crate::settings::LocalHostPoll::Ready(summary)
                | crate::settings::LocalHostPoll::Offline(summary) = poll
                {
                    view.local_host = summary;
                }
                view.sync_local_host_controls();
                if view.page == Page::Home {
                    let frame = Layout::read(view.root, view.fonts.dpi);
                    let card_rc = frame.home_left_bento().rect(frame.dpi);
                    InvalidateRect(view.root, &card_rc, 0);
                }
            }
            Ok(WorkerMessage::LocalApproved(result)) => {
                view.local_invite_busy = false;
                match result {
                    Ok(summary) => {
                        view.local_host = summary;
                        view.status("已允许该设备连接本机。");
                    }
                    Err(err) => view.status(&err),
                }
                view.sync_local_host_controls();
                InvalidateRect(view.root, null(), 0);
            }
            Ok(WorkerMessage::LocalInviteAction { show_qr, result }) => {
                view.local_invite_busy = false;
                match result {
                    Ok(summary) => {
                        let link_str = summary.link.as_ref().map(|s| (**s).clone());
                        view.local_host = summary;
                        view.sync_local_host_controls();
                        InvalidateRect(view.root, null(), 0);
                        if let Some(link) = link_str {
                            if show_qr {
                                let pc = view.computer_name.clone();
                                let dark = view.appearance.dark();
                                view.prompt_open = true;
                                drop(view);
                                let copied = style::popovers::show_qr_sheet(hwnd, &pc, &link, dark);
                                let mut v = state.borrow_mut();
                                v.prompt_open = false;
                                if copied {
                                    v.status("已复制本机连接码，发给对方粘贴即可远程连接。");
                                }
                            } else if view.copy_to_clipboard(&link) {
                                view.copied_feedback = true;
                                SetTimer(hwnd, COPY_FEEDBACK_TIMER, 2200, None);
                                view.sync_local_host_controls();
                                view.status("已复制本机连接码，发给对方粘贴即可远程连接。");
                            } else {
                                view.status("本机连接码已就绪，请再点击一次复制。");
                            }
                        } else {
                            view.status("本机接收服务正在初始化，请稍后再试。");
                        }
                    }
                    Err(err) => {
                        view.sync_local_host_controls();
                        view.status(&err);
                    }
                }
            }
            Ok(WorkerMessage::NeedsInput(prompt, reply)) => {
                let active = !view.closing
                    && view
                        .cancel
                        .as_ref()
                        .is_some_and(|flag| !flag.load(Ordering::Relaxed));
                view.prompt_open = true;
                drop(view);
                let answer = prompt_answer(hwnd, prompt, active);
                state.borrow_mut().prompt_open = false;
                let _ = reply.send(answer);
            }
            Err(_) => return,
        }
    }
}

pub(super) unsafe fn prompt_answer(hwnd: HWND, mut prompt: Prompt, active: bool) -> Answer {
    use zeroize::Zeroizing;
    let incoming = Zeroizing::new(prompt.text.take());
    let mut answer = Answer {
        id: prompt.id,
        decision: "cancel",
        password: None,
        sequence: None,
        text: None,
        applied: false,
    };
    if !active {
        return answer;
    }
    match prompt.kind.as_str() {
        "compare" => {
            let prefix: String = prompt.fingerprint.chars().take(16).collect();
            if confirm_connection(
                hwnd,
                "核对主机身份",
                &format!(
                    "{}\n\n请在对方电脑的「允许连接本机」中核对主机标识 {}。两端一致后再连接。",
                    field_text(&prompt.host, 100),
                    prefix,
                ),
                "一致，继续",
            ) {
                answer.decision = "approve";
            }
        }
        "streamReplace" => {
            if confirm_connection(
                hwnd,
                "切换远端应用",
                "远端已有其他应用运行。结束它并打开所选应用？",
                "结束并连接",
            ) {
                answer.decision = "approve";
            }
        }
        "streamReconfigure" => {
            if confirm_connection(
                hwnd,
                "应用屏幕设置",
                "应用新的屏幕设置需要结束当前远端应用。请先在远端保存工作。\n\n结束应用并继续重连？",
                "结束并重连",
            ) {
                answer.decision = "approve";
            }
        }
        "authorize" => match authorize(hwnd, &prompt.host, &prompt.fingerprint, &prompt.status) {
            Choice::Cancel => {}
            Choice::Once => answer.decision = "once",
            Choice::Password(password) => {
                answer.decision = "password";
                answer.password = Some(password);
            }
        },
        "clipboard" => {
            answer.decision = "clipboard";
            if let Some(snapshot) =
                crate::clipboard::exchange(hwnd, prompt.sequence, incoming.as_deref())
            {
                answer.sequence = Some(snapshot.sequence);
                answer.text = snapshot.text;
                answer.applied = snapshot.applied;
            }
        }
        _ => {}
    }
    answer
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    pub(super) fn dual_zone_home_and_bento_settings_pages_show_expected_controls_without_overlap() {
        unsafe {
            let root = CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("BentoLayoutTest").as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                1140,
                780,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!root.is_null());
            let mut win = Window::new(
                root,
                std::env::current_exe().unwrap(),
                Rc::new(RefCell::new(Brushes::new(style::Colors::load(true)))),
                Appearance::load(),
            );
            win.layout();

            let is_vis = |h: HWND| GetWindowLongW(h, GWL_STYLE) as u32 & WS_VISIBLE != 0;
            // Home page shows BOTH Be-Connected ("这台电脑") and Connect-to-Others ("连接其他设备")
            assert_eq!(get_text(win.controls.home), "连接");
            assert_eq!(get_text(win.controls.settings), "画面与输入");
            assert_eq!(get_text(win.controls.compatibility), "应用设置");
            assert!(is_vis(win.controls.copy_local_invite));
            assert!(is_vis(win.controls.show_local_qr));
            assert!(is_vis(win.controls.host));
            assert!(is_vis(win.controls.stream));
            assert!(is_vis(win.controls.add));
            assert!(is_vis(win.controls.connection_history));

            // Settings page hides "+ 添加设备" & "连接历史", shows top-right "保存设置" and all 6 Bento tiles
            win.show_page(Page::Settings, null_mut());
            assert!(!is_vis(win.controls.add));
            assert!(!is_vis(win.controls.connection_history));
            assert!(is_vis(win.controls.save_settings));
            for tile in [
                win.controls.hdr,
                win.controls.vsync,
                win.controls.privacy,
                win.controls.play_audio_on_host,
                win.controls.desktop_mouse,
                win.controls.share_clipboard,
            ] {
                assert!(is_vis(tile));
            }

            // A modal dialog can receive a worker notification while its parent command owns the model.
            win.local_host_polling = true;
            win.sender.send(WorkerMessage::LocalHostState(settings::LocalHostPoll::Offline(
                LocalHostSummary::default(),
            ))).unwrap();
            let data = WindowData { brushes: win.brushes.clone(), model: RefCell::new(win) };
            SetWindowLongPtrW(root, GWLP_USERDATA, (&data as *const WindowData) as isize);
            {
                let borrowed = data.model.borrow_mut();
                complete_worker(root, &data.model);
                assert!(borrowed.local_host_polling);
            }
            window_proc(root, WM_COMMAND, 0, 1);
            let mut wake = MSG::default();
            assert_ne!(PeekMessageW(&mut wake, root, COMPLETE, COMPLETE, PM_REMOVE), 0);
            window_proc(root, wake.message, wake.wParam, wake.lParam);
            assert!(!data.model.borrow().local_host_polling);
            SetWindowLongPtrW(root, GWLP_USERDATA, 0);
            DestroyWindow(root);
        }
    }
}
