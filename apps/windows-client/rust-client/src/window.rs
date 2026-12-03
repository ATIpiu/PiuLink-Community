use crate::{
    auth_dialog::{authorize, confirm_connection, field_text, Choice},
    commands::{
        Action, Answer, Application, Backend, Device, Display, Prompt, Reply, StreamSettings,
    },
    native_files::FileReceiver,
    settings::{self, Appearance, Layout as SettingsLayout},
    window_style::{self as style, Bounds, Brushes, Fonts},
};
use rand::Rng;
use std::{
    cell::RefCell,
    ffi::c_void,
    path::PathBuf,
    ptr::{null, null_mut},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, RECT, WPARAM,
    },
    Graphics::Gdi::*,
    System::{
        LibraryLoader::GetModuleHandleW,
        SystemServices::{SS_CENTERIMAGE, SS_ENDELLIPSIS, SS_LEFTNOWORDWRAP},
        Threading::CreateMutexW,
    },
    UI::{
        Controls::{DRAWITEMSTRUCT, EM_SETLIMITTEXT},
        HiDpi::{
            GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwarenessContext,
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        },
        WindowsAndMessaging::*,
    },
};

mod connection_history;
mod files;
mod history;
mod presentation;
mod qr_import;
mod reconfigure;

use connection_history::{HistoryRequest, OPEN_CONNECTION_HISTORY};
use history::{AppView, RECENT_DEVICE_COUNT};
use reconfigure::{ActiveStream, PendingReconfigure, StreamDestination, STREAM_SETTINGS_TIMER};
use uuid::Uuid;

const COMPLETE: u32 = WM_APP + 1;
const DEVICES: u16 = 100;
const APPLICATIONS: u16 = 101;
const LOAD: u16 = 102;
const DISCOVER: u16 = 103;
const SAVE: u16 = 104;
const REMOVE: u16 = 105;
const PAIR: u16 = 106;
const LOAD_APPS: u16 = 107;
const LOAD_DISPLAYS: u16 = 108;
const WAKE: u16 = 109;
const QUIT_REMOTE: u16 = 110;
const STREAM: u16 = 111;
const CANCEL: u16 = 112;
const COMPATIBILITY: u16 = 113;
const FILE_TRANSFER: u16 = 114;
const SAVE_SETTINGS: u16 = 115;
const KEY_MAPPINGS: u16 = 116;
const HOME: u16 = 117;
const SETTINGS: u16 = 118;
const ADD: u16 = 119;
const HOST: u16 = 120;
const SELECTED_APP: u16 = 121;
const EDIT_DEVICE: u16 = 122;
const TITLE: u16 = 124;
const SUBTITLE: u16 = 125;
const STATUS: u16 = 126;
const DEVICES_LABEL: u16 = 127;
const SELECTED_DEVICE: u16 = 128;
const SELECTED_DETAIL: u16 = 129;
const ADVANCED_PROFILE: u16 = 130;
const RESOLUTION_PRESET: u16 = 131;
const FPS_PRESET: u16 = 135;
const RESOLUTION_FIELD: u16 = 139;
const FPS_FIELD: u16 = 140;
const DEVICE_ROUTES: u16 = 141;
const DEVICE_SSH: u16 = 142;
const IMPORT_QR: u16 = 143;
const RECENT_DEVICES_LABEL: u16 = 144;
const RECENT_DEVICE_FIRST: u16 = 145;
const APPS_ALL: u16 = 148;
const APPS_RECENT: u16 = 149;
const CONNECTION_HISTORY: u16 = 150;
const CONNECTION_STATUS: u16 = 151;
const APPS_FAVORITES: u16 = 152;
const APPS_SEARCH: u16 = 153;
const APP_FAVORITE: u16 = 154;
const CONNECTION_HEADING: u16 = 155;
const RESOLUTION_PRESETS: [(&str, &str); 4] = [
    ("720p", "1280x720"),
    ("1080p", "1920x1080"),
    ("1440p", "2560x1440"),
    ("4K", "3840x2160"),
];
const FPS_PRESETS: [&str; 4] = ["30", "60", "90", "120"];
const ACTIVATE: u32 = WM_APP + 2;
const OPEN_LOCAL_ACCESS: u32 = WM_APP + 3;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Home,
    Settings,
    Add,
}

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
        let title = wide("PiuLink 控制端");
        let dpi = GetDpiForSystem().max(96) as i32;
        let mut desktop = windows_sys::Win32::Foundation::RECT::default();
        let (mut width, mut height) = (1120 * dpi / 96, 764 * dpi / 96);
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

struct InstanceMutex(windows_sys::Win32::Foundation::HANDLE);

struct WindowData {
    model: RefCell<Window>,
    brushes: Rc<RefCell<Brushes>>,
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
            return presentation::control_color(
                &state.brushes.borrow(),
                message,
                wparam as HDC,
                lparam as HWND,
            ) as isize;
        }
        if let Ok(mut state) = state.model.try_borrow_mut() {
            match message {
                WM_SIZE => {
                    state.layout();
                    return 0;
                }
                WM_TIMER if wparam == STREAM_SETTINGS_TIMER => {
                    state.refresh_stream_settings();
                    state.tick_connection_progress();
                    return 0;
                }
                WM_ERASEBKGND => return 1,
                WM_PAINT => {
                    state.paint();
                    return 0;
                }
                WM_DRAWITEM => {
                    if state.draw_item(&*(lparam as *const DRAWITEMSTRUCT)) {
                        return 1;
                    }
                }
                WM_GETMINMAXINFO => {
                    let info = &mut *(lparam as *mut MINMAXINFO);
                    let ratio = GetDpiForWindow(hwnd).max(96) as i32;
                    info.ptMinTrackSize.x = 830 * ratio / 96;
                    info.ptMinTrackSize.y = 630 * ratio / 96;
                    return 0;
                }
                WM_DPICHANGED => {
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
                    state.layout();
                    return 0;
                }
                WM_COMMAND
                    if lparam != 0
                        || (wparam as u16 == IDCANCEL as u16 && state.connection_banner) =>
                {
                    state.command(wparam as u16, (wparam >> 16) as u16);
                    return 0;
                }
                OPEN_LOCAL_ACCESS => {
                    state.open_local_access();
                    return 0;
                }
                WM_CLOSE => {
                    if state.is_busy() {
                        state.closing = true;
                        state.cancel_jobs();
                        state.sync_worker_ui();
                        state.status("正在关闭客户端服务…");
                    } else {
                        DestroyWindow(hwnd);
                    }
                    return 0;
                }
                _ => {}
            }
        }
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

struct Window {
    root: HWND,
    executable: PathBuf,
    controls: Controls,
    fonts: Fonts,
    brushes: Rc<RefCell<Brushes>>,
    appearance: Appearance,
    page: Page,
    editing_device: Option<String>,
    file_receiver: Option<ActiveFileReceiver>,
    saved: Vec<Device>,
    discovered: Vec<Device>,
    visible: Vec<Device>,
    recent_targets: Vec<String>,
    apps: Option<Vec<Application>>,
    app_catalog_host: Option<String>,
    app_rows: Vec<Application>,
    app_view: AppView,
    displays: Vec<Display>,
    display_choice: Option<String>,
    profile_extras: crate::profile_settings::StreamExtras,
    sender: mpsc::Sender<WorkerMessage>,
    receiver: mpsc::Receiver<WorkerMessage>,
    cancel: Option<Arc<AtomicBool>>,
    stream: Option<ActiveStream>,
    connection_banner: bool,
    connection_tick: u8,
    animate_connection: bool,
    reconfigure: Option<PendingReconfigure>,
    history_request: Option<HistoryRequest>,
    history_open: bool,
    closing: bool,
    prompt_open: bool,
}

enum WorkerMessage {
    Completed(Result<Reply, String>),
    DeviceActivity(Device),
    ReconfigureSaved(Result<Reply, String>),
    NeedsInput(Prompt, mpsc::Sender<Answer>),
    Status(String),
    FileStatus(String),
    FileFinished(Result<FileOutcome, String>),
    QrImported(Result<qr_import::Import, &'static str>),
}

enum FileOutcome {
    Sent,
    Listening(ActiveFileReceiver),
    Cancelled,
}

struct ActiveFileReceiver {
    listener: FileReceiver,
    _route: Option<crate::invite::Route>,
}

unsafe fn complete_worker(hwnd: HWND, state: &RefCell<Window>) {
    // Auth dialogs run a nested Win32 message loop. Release the state borrow
    // before opening one and drain anything queued when it closes.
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

unsafe fn prompt_answer(hwnd: HWND, mut prompt: Prompt, active: bool) -> Answer {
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

impl Window {
    unsafe fn new(
        root: HWND,
        executable: PathBuf,
        brushes: Rc<RefCell<Brushes>>,
        appearance: Appearance,
    ) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            root,
            executable,
            controls: Controls::new(root),
            fonts: Fonts::new(GetDpiForWindow(root).max(96) as i32),
            brushes,
            appearance,
            page: Page::Home,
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

    unsafe fn layout(&mut self) {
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
        RedrawWindow(
            self.root,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
        );
    }

    unsafe fn show_page(&mut self, page: Page, focus: HWND) {
        self.page = page;
        self.layout();
        if !focus.is_null() {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(focus);
        }
    }

    unsafe fn open_host(&self, argument: &str) {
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

    fn host_executable(&self) -> Option<PathBuf> {
        Some(
            self.executable
                .parent()?
                .parent()?
                .join("PiuLink Host")
                .join("PiuLink.Host.exe"),
        )
    }

    unsafe fn status(&self, message: &str) {
        set_text(self.controls.status, message);
        set_text(self.controls.connection_status, message);
    }

    unsafe fn start(&mut self, action: Action, message: &str) {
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
            settings::record_event(if result.is_err() {
                "app.error"
            } else {
                "app.event"
            });
            let _ = sender.send(WorkerMessage::Completed(result));
            PostMessageW(window as HWND, COMPLETE, 0, 0);
        });
    }

    unsafe fn command(&mut self, id: u16, notification: u16) {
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
                    && (matches!(id, SAVE_SETTINGS | ADVANCED_PROFILE)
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
            (HOST, BN_CLICKED) => self.open_local_access(),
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
            (PAIR, BN_CLICKED) => {
                if let Some(device) = self.selected() {
                    let target = device.target().to_owned();
                    let pin = format!("{:04}", rand::thread_rng().gen_range(0..10_000));
                    self.start(
                        Action::Pair(target, pin.clone()),
                        &format!("请在远端 PiuLink Host 输入 PIN {pin}。"),
                    );
                } else {
                    self.status("请先选择一台电脑。");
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
                    Ok((settings, display)) => self.start(
                        Action::Configure(id, settings, display),
                        "正在保存该设备的连接设置…",
                    ),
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
                    // The modal can consume posted worker wakes while Window is borrowed.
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
            }
            _ => {}
        }
    }

    unsafe fn open_local_access(&self) {
        if let Err(message) = crate::settings::open_local_access(self.root, &self.executable) {
            self.status(&message);
        }
    }

    unsafe fn open_device_routes(&mut self) {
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

    unsafe fn open_ssh(&self) {
        let Some(profile) = self.selected().and_then(|device| device.id.as_deref()) else {
            self.status("请先保存这台电脑，再设置 SSH。");
            return;
        };
        if let Err(message) = settings::open_device_ssh(self.root, &self.executable, profile) {
            self.status(&message);
        }
    }

    unsafe fn with_target(&mut self, action: impl FnOnce(String) -> Action, message: &str) {
        if let Some(device) = self.selected() {
            self.start(action(device.target().to_owned()), message);
        } else {
            self.status("请先选择一台电脑。");
        }
    }

    unsafe fn selected(&self) -> Option<&Device> {
        selected(self.controls.devices, LB_GETCURSEL).and_then(|index| self.visible.get(index))
    }

    unsafe fn rebuild_devices(&mut self, select_target: Option<&str>) {
        self.rebuild_device_list(select_target);
        self.device_changed();
    }

    unsafe fn rebuild_device_list(&mut self, select_target: Option<&str>) {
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

    unsafe fn device_changed(&mut self) {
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
            .unwrap_or("通过局域网发现电脑，或使用地址和邀请链接添加。");
        set_text(self.controls.selected_detail, details);
        InvalidateRect(self.root, null(), 1);
        let settings = device
            .and_then(|device| device.stream_settings)
            .unwrap_or_default();
        self.populate_settings(&settings);
        self.layout();
        InvalidateRect(self.controls.devices, null(), 0);
        InvalidateRect(self.controls.stream, null(), 0);
    }

    unsafe fn populate_settings(&mut self, settings: &StreamSettings) {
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

    unsafe fn enter_desktop(&mut self) {
        self.enter_desktop_via(None);
    }

    unsafe fn enter_desktop_via(&mut self, route_id: Option<Uuid>) {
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

    unsafe fn start_stream(&mut self) {
        let app =
            selected(self.controls.apps, LB_GETCURSEL).and_then(|index| self.app_rows.get(index));
        let Some(app) = app.cloned() else {
            self.status("请先读取并选择要连接的远程应用。");
            return;
        };
        self.launch_app(app);
    }

    unsafe fn launch_app(&mut self, app: Application) {
        self.launch_app_via(app, None, checked(self.controls.privacy));
    }

    unsafe fn launch_app_via(&mut self, app: Application, route_id: Option<Uuid>, privacy: bool) {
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

    unsafe fn stream_settings(&self) -> Result<(StreamSettings, Option<String>), String> {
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
            extras: self.profile_extras.clone(),
        };
        Ok((settings, self.selected_display()))
    }

    unsafe fn complete(&mut self, result: Result<Reply, String>) {
        let cancelled = self
            .cancel
            .take()
            .is_some_and(|flag| flag.load(Ordering::Acquire));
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
            Ok(Reply::Paired) => {
                self.with_target(Action::Apps, "配对成功，正在读取应用…");
                return;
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

    unsafe fn update_displays(&mut self, displays: Vec<Display>) {
        self.display_choice = self.selected_display();
        self.displays = displays;
        self.rebuild_display_options();
    }

    unsafe fn selected_display(&self) -> Option<String> {
        let index = selected(self.controls.display, CB_GETCURSEL)?.checked_sub(1)?;
        self.displays
            .get(index)
            .map(|display| display.device_id.clone())
            .or_else(|| self.display_choice.clone())
    }

    unsafe fn rebuild_display_options(&self) {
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

    unsafe fn update_configured_device(&mut self, device: Device) {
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

struct Layout {
    dpi: i32,
    width: i32,
    height: i32,
    rail: i32,
    main: i32,
    body: i32,
}

impl Layout {
    unsafe fn read(hwnd: HWND, dpi: i32) -> Self {
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect);
        let width = rect.right * 96 / dpi;
        let height = rect.bottom * 96 / dpi;
        let rail = (width * 25 / 100).clamp(212, 272);
        let main = rail + 30;
        Self {
            dpi,
            width,
            height,
            rail,
            main,
            body: width - main - 30,
        }
    }

    fn connection_cancel(&self) -> Bounds {
        Bounds::new(self.width - 299, 253, 113, 38)
    }

    fn connection_progress(&self) -> Bounds {
        let left = self.main + 26;
        Bounds::new(left, 270, self.connection_cancel().x - left - 20, 4)
    }
}

fn safe_address(address: &str) -> &str {
    if address.contains("://") || address.contains("/i/") {
        "PiuLink 邀请"
    } else {
        address
    }
}

struct Controls {
    title: HWND,
    subtitle: HWND,
    home: HWND,
    settings: HWND,
    add: HWND,
    connection_history: HWND,
    host: HWND,
    edit_device: HWND,
    device_routes: HWND,
    device_ssh: HWND,
    start_app: HWND,
    selected_detail: HWND,
    apps_title: HWND,
    recent_devices_label: HWND,
    recent_devices: [HWND; RECENT_DEVICE_COUNT],
    apps_all: HWND,
    apps_recent: HWND,
    apps_favorites: HWND,
    app_search_label: HWND,
    app_search: HWND,
    app_favorite: HWND,
    load: HWND,
    discover: HWND,
    compatibility: HWND,
    key_mappings: HWND,
    devices_label: HWND,
    devices: HWND,
    name_label: HWND,
    add_name: HWND,
    address_label: HWND,
    add_address: HWND,
    import_qr: HWND,
    save: HWND,
    remove: HWND,
    selected: HWND,
    pair: HWND,
    load_apps: HWND,
    load_displays: HWND,
    wake: HWND,
    quit_remote: HWND,
    file_transfer: HWND,
    apps: HWND,
    settings_label: HWND,
    save_settings: HWND,
    advanced_profile: HWND,
    resolution: HWND,
    fps: HWND,
    resolution_presets: [HWND; RESOLUTION_PRESETS.len()],
    fps_presets: [HWND; FPS_PRESETS.len()],
    bitrate: HWND,
    rate: HWND,
    mode: HWND,
    codec: HWND,
    audio: HWND,
    display: HWND,
    setting_labels: [HWND; 8],
    hdr: HWND,
    desktop_mouse: HWND,
    play_audio_on_host: HWND,
    vsync: HWND,
    privacy: HWND,
    share_clipboard: HWND,
    stream: HWND,
    status: HWND,
    connection_heading: HWND,
    connection_status: HWND,
    cancel: HWND,
}

impl Controls {
    unsafe fn new(parent: HWND) -> Self {
        let create = |class, style, id, label| control(parent, class, style, id, label);
        let label = |id, value| create("STATIC", SS_LEFTNOWORDWRAP, id, value);
        let text = |value| label(0, value);
        let button = |id, label| create("BUTTON", WS_TABSTOP | BS_OWNERDRAW as u32, id, label);
        let checkbox = |label| create("BUTTON", WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0, label);
        let edit = |id| {
            create(
                "EDIT",
                WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32,
                id,
                "",
            )
        };
        let list = |id| {
            let owner = if id == DEVICES || id == APPLICATIONS {
                LBS_OWNERDRAWFIXED | LBS_HASSTRINGS
            } else {
                0
            };
            create(
                "LISTBOX",
                WS_TABSTOP | WS_VSCROLL | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT | owner) as u32,
                id,
                "",
            )
        };
        let combo = |values: &[&str]| {
            let handle = create(
                "COMBOBOX",
                WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32,
                0,
                "",
            );
            for value in values {
                append(handle, CB_ADDSTRING, value);
            }
            choose(handle, 0);
            handle
        };
        Self {
            title: label(TITLE, "远程控制"),
            subtitle: label(SUBTITLE, "选择电脑，进入桌面或传输文件"),
            home: button(HOME, "设备与连接"),
            settings: button(SETTINGS, "连接设置"),
            add: button(ADD, "＋ 添加设备"),
            connection_history: button(CONNECTION_HISTORY, "连接历史"),
            host: button(HOST, "允许连接本机"),
            edit_device: button(EDIT_DEVICE, "设备信息"),
            device_routes: button(DEVICE_ROUTES, "连接线路"),
            device_ssh: button(DEVICE_SSH, "SSH/SFTP"),
            start_app: button(SELECTED_APP, "连接应用"),
            selected_detail: label(
                SELECTED_DETAIL,
                "通过局域网发现电脑，或使用地址和邀请链接添加。",
            ),
            apps_title: text("远程应用"),
            recent_devices_label: label(RECENT_DEVICES_LABEL, "最近设备"),
            recent_devices: std::array::from_fn(|i| button(RECENT_DEVICE_FIRST + i as u16, "")),
            apps_all: button(APPS_ALL, "全部"),
            apps_recent: button(APPS_RECENT, "最近"),
            apps_favorites: button(APPS_FAVORITES, "收藏"),
            app_search_label: text("搜索"),
            app_search: {
                let field = edit(APPS_SEARCH);
                SendMessageW(field, EM_SETLIMITTEXT, 128, 0);
                field
            },
            app_favorite: button(APP_FAVORITE, "收藏应用"),
            load: button(LOAD, "刷新"),
            discover: button(DISCOVER, "查找局域网设备"),
            compatibility: button(COMPATIBILITY, "整合端设置"),
            key_mappings: button(KEY_MAPPINGS, "按键映射"),
            devices_label: label(DEVICES_LABEL, "我的设备"),
            devices: list(DEVICES),
            name_label: text("设备名称"),
            add_name: edit(0),
            address_label: text("地址或邀请链接"),
            add_address: edit(0),
            import_qr: button(IMPORT_QR, "导入二维码图片"),
            save: button(SAVE, "保存设备"),
            remove: button(REMOVE, "移除设备"),
            selected: label(SELECTED_DEVICE, "添加一台电脑"),
            pair: button(PAIR, "配对"),
            load_apps: button(LOAD_APPS, "读取应用"),
            load_displays: button(LOAD_DISPLAYS, "读取显示器"),
            wake: button(WAKE, "唤醒"),
            quit_remote: button(QUIT_REMOTE, "结束远端应用"),
            file_transfer: button(FILE_TRANSFER, "文件传输"),
            apps: list(APPLICATIONS),
            settings_label: text("本次连接设置"),
            save_settings: button(SAVE_SETTINGS, "保存设置"),
            advanced_profile: button(ADVANCED_PROFILE, "高级连接设置"),
            resolution: edit(RESOLUTION_FIELD),
            fps: edit(FPS_FIELD),
            resolution_presets: std::array::from_fn(|index| {
                button(
                    RESOLUTION_PRESET + index as u16,
                    RESOLUTION_PRESETS[index].0,
                )
            }),
            fps_presets: std::array::from_fn(|index| {
                button(FPS_PRESET + index as u16, FPS_PRESETS[index])
            }),
            bitrate: edit(0),
            rate: combo(&["固定", "自动 · 均衡", "自动 · 稳定", "自动 · 画质"]),
            mode: combo(&["全屏", "窗口", "无边框全屏"]),
            codec: combo(&["自动", "H.264", "HEVC", "AV1"]),
            audio: combo(&["立体声", "5.1 声道", "7.1 声道"]),
            display: combo(&["自动选择"]),
            setting_labels: [
                "分辨率",
                "帧率",
                "码率 Kbps",
                "码率模式",
                "窗口模式",
                "视频编码",
                "声道",
                "显示器",
            ]
            .map(text),
            hdr: checkbox("HDR"),
            desktop_mouse: checkbox("桌面鼠标"),
            play_audio_on_host: checkbox("主机播放声音"),
            vsync: checkbox("垂直同步"),
            privacy: checkbox("隐私屏"),
            share_clipboard: checkbox("文本剪贴板"),
            stream: button(STREAM, "进入桌面"),
            status: create("STATIC", 0, STATUS, ""),
            connection_heading: label(CONNECTION_HEADING, "正在建立串流"),
            connection_status: create(
                "STATIC",
                SS_CENTERIMAGE | SS_ENDELLIPSIS,
                CONNECTION_STATUS,
                "",
            ),
            cancel: button(CANCEL, "取消"),
        }
    }

    unsafe fn set_busy(&self, busy: bool) {
        for handle in [
            self.load,
            self.home,
            self.settings,
            self.add,
            self.connection_history,
            self.host,
            self.edit_device,
            self.device_routes,
            self.device_ssh,
            self.apps_all,
            self.apps_recent,
            self.apps_favorites,
            self.app_search,
            self.start_app,
            self.discover,
            self.compatibility,
            self.key_mappings,
            self.devices,
            self.apps,
            self.save,
            self.import_qr,
            self.remove,
            self.pair,
            self.load_apps,
            self.load_displays,
            self.wake,
            self.quit_remote,
            self.file_transfer,
            self.stream,
        ]
        .into_iter()
        .chain(self.recent_devices)
        {
            set_enabled(handle, !busy);
        }
        self.enable_profile_fields(!busy);
        set_enabled(self.privacy, !busy);
        set_enabled(self.cancel, busy);
    }

    unsafe fn enable_profile_fields(&self, enabled: bool) {
        for handle in [
            self.save_settings,
            self.advanced_profile,
            self.resolution,
            self.fps,
            self.bitrate,
            self.rate,
            self.mode,
            self.codec,
            self.audio,
            self.display,
            self.hdr,
            self.desktop_mouse,
            self.play_audio_on_host,
            self.vsync,
            self.share_clipboard,
        ]
        .into_iter()
        .chain(self.resolution_presets)
        .chain(self.fps_presets)
        {
            set_enabled(handle, enabled);
        }
    }

    unsafe fn set_fonts(&self, fonts: &Fonts) {
        let groups: &[(HFONT, &[HWND])] = &[
            (fonts.title, &[self.title]),
            (fonts.hero, &[self.selected]),
            (
                fonts.emphasis,
                &[
                    self.devices_label,
                    self.recent_devices_label,
                    self.apps_title,
                    self.settings_label,
                    self.connection_heading,
                ],
            ),
            (fonts.small, &[self.status]),
            (
                fonts.body,
                &[
                    self.subtitle,
                    self.selected_detail,
                    self.connection_status,
                    self.add_name,
                    self.add_address,
                    self.app_search_label,
                    self.app_search,
                    self.name_label,
                    self.address_label,
                    self.resolution,
                    self.fps,
                    self.bitrate,
                    self.rate,
                    self.mode,
                    self.codec,
                    self.audio,
                    self.display,
                    self.hdr,
                    self.desktop_mouse,
                    self.play_audio_on_host,
                    self.vsync,
                    self.privacy,
                    self.share_clipboard,
                ],
            ),
            (fonts.body, &self.setting_labels),
        ];
        for &(font, handles) in groups {
            for &handle in handles {
                SendMessageW(handle, WM_SETFONT, font as usize, 0);
            }
        }
        SendMessageW(
            self.devices,
            LB_SETITEMHEIGHT,
            0,
            (56 * fonts.dpi / 96) as isize,
        );
        SendMessageW(
            self.apps,
            LB_SETITEMHEIGHT,
            0,
            (34 * fonts.dpi / 96) as isize,
        );
    }

    unsafe fn layout(
        &self,
        frame: Layout,
        page: Page,
        editing: bool,
        presets: bool,
        recent_count: usize,
        connecting: bool,
    ) {
        let Layout {
            dpi,
            width,
            height,
            rail,
            main,
            body,
        } = frame;
        let show = |handle, visible: bool, x, y, w: i32, h: i32| {
            if !visible {
                ShowWindow(handle, SW_HIDE);
                return;
            }
            let bounds = Bounds::new(x, y, w.max(1), h.max(1)).rect(dpi);
            SetWindowPos(
                handle,
                null_mut(),
                bounds.left,
                bounds.top,
                bounds.right - bounds.left,
                bounds.bottom - bounds.top,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        };
        let home = page == Page::Home;
        let connecting = home && connecting;
        let settings = page == Page::Settings;
        let add = page == Page::Add;
        set_text(
            self.title,
            if home {
                "远程控制"
            } else if settings {
                "连接设置"
            } else if editing {
                "设备信息"
            } else {
                "添加设备"
            },
        );
        set_text(
            self.subtitle,
            if home {
                "选择电脑，进入桌面或传输文件"
            } else if settings {
                "调整画面、声音和输入，或将设置保存到这台设备"
            } else {
                "使用电脑地址或 PiuLink 邀请链接"
            },
        );
        show(self.home, true, 16, 78, rail - 32, 39);
        show(self.settings, true, 16, 121, rail - 32, 39);
        show(self.devices_label, true, 25, 189, rail - 100, 26);
        show(self.load, true, rail - 74, 189, 56, 26);
        show(
            self.devices,
            self.has_devices(),
            16,
            225,
            rail - 32,
            height - 405,
        );
        show(self.discover, true, 16, height - 170, rail - 32, 37);
        show(self.host, true, 16, height - 95, rail - 32, 40);
        let show_history = home || (add && !editing);
        let title_width = body - if show_history { 282 } else { 150 };
        show(self.title, true, main, 27, title_width, 42);
        show(self.subtitle, true, main, 76, body - 145, 24);
        show(
            self.connection_history,
            show_history,
            width - 287,
            34,
            114,
            39,
        );
        show(self.add, true, width - 164, 34, 134, 39);
        show(self.status, !connecting, main + 5, height - 45, body - 108, 27);
        if connecting {
            let Bounds { x, y, w, h } = frame.connection_cancel();
            show(self.cancel, true, x, y, w, h);
        } else {
            show(self.cancel, true, width - 119, height - 49, 89, 35);
        }

        let apps_y = history::home_apps_y(recent_count != 0);
        show(self.selected, home, main + 26, 151, body - 175, 43);
        show(
            self.selected_detail,
            home && !connecting,
            main + 27,
            200,
            body - 190,
            24,
        );
        show(
            self.connection_heading,
            connecting,
            main + 26,
            202,
            body - 185,
            24,
        );
        show(
            self.connection_status,
            connecting,
            main + 26,
            226,
            body - 185,
            25,
        );
        show(self.stream, home && !connecting, main + 26, 250, 140, 44);
        show(self.file_transfer, home && !connecting, main + 178, 250, 108, 44);
        show(self.device_ssh, home && !connecting, main + 298, 250, 100, 44);
        show(
            self.recent_devices_label,
            home && recent_count != 0,
            main + 3,
            319,
            body,
            25,
        );
        let recent_width = (body - 2 * 9) / RECENT_DEVICE_COUNT as i32;
        for (i, button) in self.recent_devices.iter().copied().enumerate() {
            show(
                button,
                home && i < recent_count,
                main + i as i32 * (recent_width + 9),
                347,
                recent_width,
                36,
            );
        }
        let toolbar_y = apps_y + 12;
        let compact = body < 568;
        let filter_x = main + if compact { 15 } else { 93 };
        let search_x = filter_x + 142;
        let search_width = (width - 313 - search_x).min(190);
        let show_search = home && search_width >= 38;
        show(
            self.apps_title,
            home && !compact,
            main + 18,
            toolbar_y,
            72,
            31,
        );
        show(self.apps_all, home, filter_x, toolbar_y, 40, 32);
        show(self.apps_recent, home, filter_x + 46, toolbar_y, 40, 32);
        show(self.apps_favorites, home, filter_x + 92, toolbar_y, 40, 32);
        show(self.app_search_label, show_search, search_x, toolbar_y + 7, 35, 24);
        show(
            self.app_search,
            show_search,
            search_x + 36,
            toolbar_y + 4,
            search_width,
            26,
        );
        show(self.app_favorite, home, width - 269, toolbar_y, 75, 32);
        show(self.load_apps, home, width - 187, toolbar_y, 67, 32);
        show(self.start_app, home, width - 113, toolbar_y, 67, 32);
        show(
            self.apps,
            home && SendMessageW(self.apps, LB_GETCOUNT, 0, 0) > 0,
            main + 15,
            apps_y + 52,
            body - 30,
            height - apps_y - 159,
        );
        for (handle, x, w) in [
            (self.pair, 0, 61),
            (self.wake, 69, 65),
            (self.edit_device, 142, 86),
            (self.quit_remote, 236, 116),
            (self.device_routes, 360, 104),
        ] {
            show(handle, home, main + x, height - 96, w, 33);
        }

        show(
            self.settings_label,
            settings,
            main + 20,
            127,
            body - 175,
            27,
        );
        show(self.save_settings, settings, width - 148, 123, 99, 34);
        let columns = (body - 44) / 2;
        for (index, handle) in [
            self.resolution,
            self.fps,
            self.bitrate,
            self.rate,
            self.mode,
            self.codec,
            self.audio,
            self.display,
        ]
        .into_iter()
        .enumerate()
        {
            let x = main + 21 + (index % 2) as i32 * columns;
            let y = 169 + (index / 2) as i32 * 49 + if presets && index > 1 { 26 } else { 0 };
            show(self.setting_labels[index], settings, x, y + 2, 79, 23);
            show(
                handle,
                settings,
                x + 80,
                y,
                columns - 95,
                if index >= 3 { 200 } else { 26 },
            );
        }
        let preset_width = (columns - 96) / 4;
        for (column, handles) in [&self.resolution_presets, &self.fps_presets]
            .into_iter()
            .enumerate()
        {
            for (index, &handle) in handles.iter().enumerate() {
                show(
                    handle,
                    settings && presets,
                    main + 101 + column as i32 * columns + index as i32 * preset_width,
                    199,
                    preset_width - 4,
                    23,
                );
            }
        }
        for (index, handle) in [
            self.hdr,
            self.desktop_mouse,
            self.play_audio_on_host,
            self.vsync,
            self.privacy,
            self.share_clipboard,
        ]
        .into_iter()
        .enumerate()
        {
            show(
                handle,
                settings,
                main + 20 + (index % 3) as i32 * (body - 37) / 3,
                378 + (index / 3) as i32 * 35,
                (body - 37) / 3 - 4,
                28,
            );
        }
        show(self.load_displays, settings, main, height - 96, 105, 33);
        show(self.key_mappings, settings, main + 114, height - 96, 97, 33);
        show(
            self.advanced_profile,
            settings,
            main + 220,
            height - 96,
            117,
            33,
        );
        show(
            self.compatibility,
            settings,
            width - 140,
            height - 96,
            110,
            33,
        );

        show(self.name_label, add, main + 22, 143, body - 44, 24);
        show(self.add_name, add, main + 22, 177, body - 44, 31);
        show(self.address_label, add, main + 22, 233, body - 44, 24);
        show(self.add_address, add, main + 22, 267, body - 44, 31);
        show(self.save, add, main + 22, 335, 120, 38);
        show(self.import_qr, add && !editing, main + 155, 335, 151, 38);
        show(self.remove, add && editing, width - 153, 335, 102, 38);
    }

    unsafe fn has_devices(&self) -> bool {
        SendMessageW(self.devices, LB_GETCOUNT, 0, 0) > 0
    }

    unsafe fn redraw_presets(&self) {
        for &handle in self.resolution_presets.iter().chain(&self.fps_presets) {
            InvalidateRect(handle, null(), 0);
        }
    }
}

fn preset_index(id: u16) -> Option<(bool, usize)> {
    for (resolution, base, count) in [
        (true, RESOLUTION_PRESET, RESOLUTION_PRESETS.len()),
        (false, FPS_PRESET, FPS_PRESETS.len()),
    ] {
        if let Some(index) = id
            .checked_sub(base)
            .filter(|&offset| (offset as usize) < count)
        {
            return Some((resolution, index as usize));
        }
    }
    None
}

pub(super) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

unsafe fn control(parent: HWND, class: &str, style: u32, id: u16, label: &str) -> HWND {
    let handle = CreateWindowExW(
        0,
        wide(class).as_ptr(),
        wide(label).as_ptr(),
        WS_CHILD | WS_VISIBLE | style,
        0,
        0,
        1,
        1,
        parent,
        id as usize as *mut c_void,
        GetModuleHandleW(null()),
        null(),
    );
    SendMessageW(
        handle,
        WM_SETFONT,
        GetStockObject(DEFAULT_GUI_FONT as i32) as usize,
        0,
    );
    handle
}

unsafe fn get_text(handle: HWND) -> String {
    let mut text = vec![0; GetWindowTextLengthW(handle).clamp(0, 8192) as usize + 1];
    let size = GetWindowTextW(handle, text.as_mut_ptr(), text.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&text[..size])
}

unsafe fn set_text(handle: HWND, label: &str) {
    SetWindowTextW(handle, wide(label).as_ptr());
}

unsafe fn set_enabled(handle: HWND, enabled: bool) {
    windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow(handle, i32::from(enabled));
}

unsafe fn append(handle: HWND, message: u32, text: &str) {
    SendMessageW(handle, message, 0, wide(text).as_ptr() as LPARAM);
}

unsafe fn reset(handle: HWND, message: u32) {
    SendMessageW(handle, message, 0, 0);
}

unsafe fn selected(handle: HWND, message: u32) -> Option<usize> {
    usize::try_from(SendMessageW(handle, message, 0, 0)).ok()
}

unsafe fn choose(handle: HWND, index: usize) {
    SendMessageW(handle, CB_SETCURSEL, index, 0);
}

unsafe fn check(handle: HWND, enabled: bool) {
    SendMessageW(handle, BM_SETCHECK, usize::from(enabled), 0);
}

unsafe fn checked(handle: HWND) -> bool {
    SendMessageW(handle, BM_GETCHECK, 0, 0) == 1
}

unsafe fn combo_value(handle: HWND, options: &[&str]) -> String {
    selected(handle, CB_GETCURSEL)
        .and_then(|index| options.get(index))
        .unwrap_or(&options[0])
        .to_string()
}

fn choice(value: &str, options: &[&str]) -> usize {
    options.iter().position(|item| *item == value).unwrap_or(0)
}

unsafe fn confirm(window: HWND, message: &str) -> bool {
    MessageBoxW(
        window,
        wide(message).as_ptr(),
        wide("PiuLink").as_ptr(),
        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
    ) == IDYES
}
