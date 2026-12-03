#[path = "settings/access.rs"]
mod access;
#[path = "settings/authorized_devices.rs"]
mod authorized_devices;
#[path = "settings/connection_history.rs"]
mod connection_history;
#[path = "settings/dialog_template.rs"]
mod dialog_template;
#[path = "settings/logs.rs"]
mod logs;
#[path = "settings/profile.rs"]
mod profile;
#[path = "settings/routes.rs"]
mod routes;
#[path = "settings/ssh.rs"]
mod ssh;
#[path = "settings/system.rs"]
mod system;
#[path = "settings/update.rs"]
mod update;

use self::system::{wide, Installation};
use crate::commands::Device;
use crate::window_style::{self as style, Bounds, Fonts};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::{LibraryLoader::GetModuleHandleW, SystemServices::SS_CENTER},
    UI::{
        Controls::{EM_SETLIMITTEXT, EM_SETSEL},
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{EnableWindow, SetFocus, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};

pub(crate) use connection_history::{choose_connection_history, Selection as HistorySelection};
pub(crate) use profile::edit_profile;
pub(crate) use routes::edit_routes;
pub(crate) use ssh::open_device_ssh;
pub(crate) use system::{Appearance, Layout, Theme};
pub(crate) const APPEARANCE_CHANGED: u32 = WM_APP + 20;

const WORKER_COMPLETE: u32 = WM_APP + 21;
const WIDTH: i32 = 752;
const HEIGHT: i32 = 580;
const APPEARANCE_TAB: u16 = 501;
const UPDATE_TAB: u16 = 502;
const DIAGNOSTIC_TAB: u16 = 503;
const GUIDE_TAB: u16 = 504;
const CLOSE: u16 = 505;
const THEME: u16 = 506;
const LAYOUT: u16 = 507;
const APPLY_APPEARANCE: u16 = 508;
const HOST_LANGUAGE: u16 = 509;
const UPDATE: u16 = 510;
const UPDATE_RESET: u16 = 511;
const PACKAGE_MANAGER: u16 = 512;
const UNINSTALL_PACKAGE: u16 = 513;
const RELOAD_LOG: u16 = 520;
const COPY_LOG: u16 = 521;
const OPEN_LOGS: u16 = 522;
const CLEAR_LOG: u16 = 523;
const UPLOAD: u16 = 524;
const REPO: u16 = 530;
const SUPPORT: u16 = 531;
const SET_HOST_LANGUAGE: u16 = 532;
const ACCESS_REFRESH: u16 = 540;
const ACCESS_INVITE: u16 = 541;
const ACCESS_STOP: u16 = 542;
const ACCESS_ALLOW: u16 = 543;
const ACCESS_APPROVE: u16 = 544;
const ACCESS_NAME: u16 = 545;
const ACCESS_PIN: u16 = 546;
const ACCESS_INFO: u16 = 547;
const ACCESS_QR: u16 = 548;
const ACCESS_BACK: u16 = 549;
const ACCESS_QR_COPY: u16 = 550;
const STATUS: u16 = 552;
const ACCESS_TIMER: usize = 1;

pub(crate) fn record_event(code: &str) {
    logs::record(code);
}

pub(crate) unsafe fn open(owner: HWND, executable: &Path) -> Result<(), String> {
    open_panel(owner, executable, Page::Appearance, Context::Settings).map(|_| ())
}

pub(crate) unsafe fn open_local_access(owner: HWND, executable: &Path) -> Result<(), String> {
    open_panel(owner, executable, Page::Access, Context::Settings).map(|_| ())
}

enum Context {
    Settings,
    Routes(routes::Panel),
    Ssh(Box<ssh::Panel>),
}

unsafe fn open_panel(
    owner: HWND,
    executable: &Path,
    page: Page,
    context: Context,
) -> Result<Option<Device>, String> {
    let class_name = wide("PiuLinkNativeSettings");
    let instance = GetModuleHandleW(null());
    let class = WNDCLASSW {
        hInstance: instance,
        lpszClassName: class_name.as_ptr(),
        lpfnWndProc: Some(window_proc),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        style: CS_HREDRAW | CS_VREDRAW,
        ..Default::default()
    };
    if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
        return Err("无法注册 PiuLink 设置窗口。".into());
    }
    let dpi = GetDpiForWindow(owner).max(96) as i32;
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: WIDTH * dpi / 96,
        bottom: HEIGHT * dpi / 96,
    };
    let flags = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
    AdjustWindowRectEx(
        &mut rect,
        flags,
        0,
        WS_EX_CONTROLPARENT | WS_EX_DLGMODALFRAME,
    );
    let mut parent = RECT::default();
    GetWindowRect(owner, &mut parent);
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let monitor = MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST);
    let mut monitor_info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    GetMonitorInfoW(monitor, &mut monitor_info);
    let work = monitor_info.rcWork;
    let x = (parent.left + (parent.right - parent.left - width) / 2)
        .clamp(work.left, (work.right - width).max(work.left));
    let y = (parent.top + (parent.bottom - parent.top - height) / 2)
        .clamp(work.top, (work.bottom - height).max(work.top));
    let hwnd = CreateWindowExW(
        WS_EX_CONTROLPARENT | WS_EX_DLGMODALFRAME,
        class_name.as_ptr(),
        wide(match page {
            Page::Access => "PiuLink · 允许连接本机",
            Page::Routes => "PiuLink · 连接线路",
            Page::Ssh | Page::SshTerminal | Page::SshFiles => "PiuLink · SSH 与 SFTP",
            _ => "PiuLink · 应用设置",
        })
        .as_ptr(),
        flags,
        x,
        y,
        width,
        height,
        owner,
        null_mut(),
        instance,
        null(),
    );
    if hwnd.is_null() {
        return Err("无法打开 PiuLink 设置窗口。".into());
    }
    let state = Box::new(RefCell::new(Dialog::new(
        hwnd, owner, executable, dpi, page, context,
    )));
    SetWindowLongPtrW(
        hwnd,
        GWLP_USERDATA,
        (&*state as *const RefCell<Dialog>) as isize,
    );
    {
        let mut state = state.borrow_mut();
        state.show(page);
        match page {
            Page::Access => {
                state.refresh_access(false);
                SetTimer(hwnd, ACCESS_TIMER, 1800, None);
            }
            Page::Routes => state.load_routes(),
            Page::Ssh => {
                state.load_ssh_fields();
                SetTimer(hwnd, ssh::TIMER, 50, None);
            }
            _ => state.load_languages(),
        }
    }
    EnableWindow(owner, 0);
    ShowWindow(hwnd, SW_SHOWNORMAL);
    SetFocus(GetDlgItem(
        hwnd,
        match page {
            Page::Access => ACCESS_NAME,
            Page::Routes => routes::LIST,
            Page::Ssh => ssh::HOST,
            _ => APPEARANCE_TAB,
        } as i32,
    ));
    let mut message = MSG::default();
    loop {
        if IsWindow(hwnd) == 0 {
            break;
        }
        let next = GetMessageW(&mut message, null_mut(), 0, 0);
        if next <= 0 {
            if next == 0 {
                PostQuitMessage(message.wParam as i32);
            }
            break;
        }
        if message.message == WM_KEYDOWN
            && message.wParam == VK_ESCAPE as usize
            && GetDlgCtrlID(message.hwnd) != i32::from(ssh::TERMINAL)
        {
            SendMessageW(hwnd, WM_CLOSE, 0, 0);
        } else if IsDialogMessageW(hwnd, &message) == 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    if IsWindow(hwnd) != 0 {
        DestroyWindow(hwnd);
    }
    EnableWindow(owner, 1);
    SetForegroundWindow(owner);
    if state.borrow().appearance_changed {
        PostMessageW(owner, APPEARANCE_CHANGED, 0, 0);
    }
    let routes = state.borrow_mut().routes.take();
    Ok(routes.and_then(|panel| panel.applied))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Appearance,
    Update,
    Diagnostics,
    Guide,
    Access,
    AuthorizedDevices,
    InviteCode,
    Routes,
    Ssh,
    SshTerminal,
    SshFiles,
}

struct Control {
    hwnd: HWND,
    bounds: Bounds,
    font: Typography,
    page: Option<Page>,
}

#[derive(Clone, Copy)]
enum Typography {
    Body,
    Title,
    Mono,
}

struct Palette {
    background: u32,
    text: u32,
    card: u32,
    border: u32,
    background_brush: HBRUSH,
    card_brush: HBRUSH,
}

impl Palette {
    unsafe fn new(dark: bool) -> Self {
        let colors = style::Colors::load(dark);
        let (background, text, card, border) =
            (colors.canvas, colors.ink, colors.card, colors.border);
        Self {
            background,
            text,
            card,
            border,
            background_brush: CreateSolidBrush(background),
            card_brush: CreateSolidBrush(card),
        }
    }
}

impl Drop for Palette {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.background_brush);
            DeleteObject(self.card_brush);
        }
    }
}

enum Work {
    Checked(Option<update::Release>),
    Downloaded(update::Prepared),
    Verified(PathBuf),
    Logs(String),
    Uploaded(String),
    AccessUpdated(access::State, AccessReply),
    AuthorizedDevices(Vec<access::AuthorizedDevice>, Option<access::DeviceOutcome>),
    Languages(Option<access::Languages>, bool),
    Routes(routes::Outcome),
    SshPublicKey(String),
}

#[derive(Clone, Copy)]
enum AccessReply {
    Quiet,
    Refreshed,
    Enabled,
    Disabled,
    Paired,
    Approved,
}

enum UpdateStage {
    Ready,
    Available(update::Release),
    Downloaded(update::Prepared),
}

struct Dialog {
    hwnd: HWND,
    owner: HWND,
    controls: Vec<Control>,
    fonts: Fonts,
    palette: Palette,
    appearance: Appearance,
    appearance_changed: bool,
    page: Page,
    heading: HWND,
    status: HWND,
    log_view: HWND,
    report_text: HWND,
    version_label: HWND,
    update_button: HWND,
    installation: Option<Installation>,
    local_access: Option<access::Target>,
    access_state: access::State,
    authorized_devices: Vec<access::AuthorizedDevice>,
    authorized_requested: bool,
    languages: Option<access::Languages>,
    invite_code: Option<qrcode::QrCode>,
    routes: Option<routes::Panel>,
    ssh: Option<Box<ssh::Panel>>,
    stage: UpdateStage,
    cancellation: Option<Arc<AtomicBool>>,
    send: mpsc::Sender<Result<Work, String>>,
    receive: mpsc::Receiver<Result<Work, String>>,
}

impl Dialog {
    unsafe fn new(
        hwnd: HWND,
        owner: HWND,
        executable: &Path,
        dpi: i32,
        page: Page,
        context: Context,
    ) -> Self {
        let appearance = Appearance::load();
        let (send, receive) = mpsc::channel();
        let (routes, ssh) = match context {
            Context::Routes(routes) => (Some(routes), None),
            Context::Ssh(ssh) => (None, Some(ssh)),
            Context::Settings => (None, None),
        };
        let mut dialog = Self {
            hwnd,
            owner,
            controls: Vec::new(),
            fonts: Fonts::new(dpi),
            palette: Palette::new(appearance.dark()),
            appearance,
            appearance_changed: false,
            page,
            heading: null_mut(),
            status: null_mut(),
            log_view: null_mut(),
            report_text: null_mut(),
            version_label: null_mut(),
            update_button: null_mut(),
            installation: if matches!(page, Page::Access | Page::Routes | Page::Ssh) {
                None
            } else {
                system::installation(executable)
            },
            local_access: access::Target::beside(executable),
            access_state: access::State::default(),
            authorized_devices: Vec::new(),
            authorized_requested: false,
            languages: None,
            invite_code: None,
            routes,
            ssh,
            stage: UpdateStage::Ready,
            cancellation: None,
            send,
            receive,
        };
        dialog.initialize();
        dialog
    }

    unsafe fn initialize(&mut self) {
        let label = |x, y, w, h| Bounds::new(x, y, w, h);
        self.heading = self.add(
            "STATIC",
            "",
            0,
            0,
            label(28, 18, 680, 40),
            None,
            Typography::Title,
        );
        self.status = self.add(
            "STATIC",
            "",
            0,
            STATUS,
            label(28, 522, 570, 46),
            None,
            Typography::Body,
        );
        self.button("关闭", CLOSE, label(624, 528, 100, 36), None);
        match self.page {
            Page::Access => return self.initialize_access(),
            Page::Routes => return self.initialize_routes(),
            Page::Ssh => return self.initialize_ssh(),
            _ => {}
        }
        for (index, (title, id)) in [
            ("外观与语言", APPEARANCE_TAB),
            ("更新", UPDATE_TAB),
            ("诊断", DIAGNOSTIC_TAB),
            ("使用帮助", GUIDE_TAB),
        ]
        .into_iter()
        .enumerate()
        {
            self.button(title, id, label(28 + index as i32 * 116, 70, 108, 33), None);
        }

        let appearance = Some(Page::Appearance);
        self.text("颜色模式", label(48, 153, 224, 22), appearance);
        let theme = self.combo(
            THEME,
            label(486, 143, 214, 160),
            appearance,
            &["跟随 Windows", "日间", "夜间"],
        );
        SendMessageW(theme, CB_SETCURSEL, self.appearance.theme as usize, 0);
        self.text(
            "使用系统颜色、日间配色或夜间配色。",
            label(48, 184, 610, 22),
            appearance,
        );
        self.text("连接设置布局", label(48, 229, 224, 22), appearance);
        let layout = self.combo(
            LAYOUT,
            label(486, 219, 214, 130),
            appearance,
            &["分组列表", "直接选档"],
        );
        SendMessageW(layout, CB_SETCURSEL, self.appearance.layout as usize, 0);
        self.text(
            "选择清晰度与帧率的输入方式。",
            label(48, 260, 610, 22),
            appearance,
        );
        self.button(
            "应用外观",
            APPLY_APPEARANCE,
            label(574, 435, 126, 35),
            appearance,
        );
        self.text("本机服务语言", label(48, 310, 224, 22), appearance);
        let host_language = self.combo(
            HOST_LANGUAGE,
            label(376, 301, 194, 164),
            appearance,
            &["正在读取…"],
        );
        SendMessageW(host_language, CB_SETCURSEL, 0, 0);
        self.button(
            "应用语言",
            SET_HOST_LANGUAGE,
            label(574, 301, 126, 32),
            appearance,
        );
        self.text(
            "切换本机接收连接时显示的状态文字。",
            label(48, 343, 650, 22),
            appearance,
        );
        EnableWindow(host_language, 0);

        let updates = Some(Page::Update);
        self.version_label = self.text("", label(48, 153, 650, 32), updates);
        let version = self
            .installation
            .as_ref()
            .map(|item| format!("当前 Windows 整合版  {}", item.version))
            .unwrap_or_else(|| "未在此目录找到已注册的 PiuLink Windows 整合版。".to_owned());
        set_text(self.version_label, &version);
        self.text(
            "下载前会确认版本。能找到旧整合包时，只下载无法复用的部分。",
            label(48, 202, 650, 38),
            updates,
        );
        self.update_button = self.button("检查更新", UPDATE, label(48, 264, 148, 38), updates);
        self.button("重新检查", UPDATE_RESET, label(210, 264, 112, 38), updates);
        self.text(
            "卸载通过 PiuLink 整合安装程序完成。",
            label(48, 388, 515, 26),
            updates,
        );
        self.button(
            "打开卸载程序…",
            UNINSTALL_PACKAGE,
            label(48, 429, 148, 36),
            updates,
        );
        self.button(
            "管理已安装应用",
            PACKAGE_MANAGER,
            label(210, 429, 148, 36),
            updates,
        );

        let diagnostics = Some(Page::Diagnostics);
        self.log_view = self.add(
            "EDIT",
            "",
            WS_VSCROLL
                | ES_MULTILINE as u32
                | ES_AUTOVSCROLL as u32
                | ES_READONLY as u32
                | WS_BORDER
                | WS_TABSTOP,
            0,
            label(48, 140, 652, 200),
            diagnostics,
            Typography::Body,
        );
        for (index, (title, id)) in [
            ("刷新日志", RELOAD_LOG),
            ("复制日志", COPY_LOG),
            ("打开日志目录", OPEN_LOGS),
            ("清空日志", CLEAR_LOG),
        ]
        .into_iter()
        .enumerate()
        {
            self.button(
                title,
                id,
                label(48 + index as i32 * 145, 352, 133, 31),
                diagnostics,
            );
        }
        self.text("提交诊断摘要", label(48, 407, 494, 24), diagnostics);
        self.report_text = self.add(
            "EDIT",
            "",
            WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            0,
            label(48, 444, 487, 36),
            diagnostics,
            Typography::Body,
        );
        SendMessageW(self.report_text, EM_SETLIMITTEXT, 500, 0);
        self.button(
            "提交诊断摘要…",
            UPLOAD,
            label(550, 444, 150, 36),
            diagnostics,
        );

        let guide = Some(Page::Guide);
        self.text(
            "1. 在被控电脑打开「允许连接本机」，获得地址或邀请。",
            label(48, 153, 645, 24),
            guide,
        );
        self.text(
            "2. 在「我的设备」添加电脑。直连配对时，请在两端核对配对码。",
            label(48, 193, 645, 24),
            guide,
        );
        self.text(
            "3. 选中设备并进入桌面。串流菜单里可以切换画面设置、显示统计或断开连接。",
            label(48, 233, 645, 38),
            guide,
        );
        self.text(
            "遇到问题时，可从「诊断」查看本机记录。",
            label(48, 288, 645, 24),
            guide,
        );
        self.button("项目主页", REPO, label(48, 421, 122, 36), guide);
        self.button("使用说明", SUPPORT, label(184, 421, 122, 36), guide);
    }

    unsafe fn text(&mut self, text: &str, bounds: Bounds, page: Option<Page>) -> HWND {
        self.add("STATIC", text, 0, 0, bounds, page, Typography::Body)
    }

    unsafe fn initialize_access(&mut self) {
        let frame = Bounds::new;
        let page = Some(Page::Access);
        self.button("刷新本机状态", ACCESS_REFRESH, frame(28, 70, 130, 33), page);
        self.button(
            "授权设备",
            authorized_devices::OPEN,
            frame(168, 70, 116, 33),
            page,
        );
        self.add(
            "STATIC",
            "正在读取本机接收状态…",
            0,
            ACCESS_INFO,
            frame(48, 147, 650, 23),
            page,
            Typography::Body,
        );
        self.text(
            "开启邀请后，将链接发给你认识并信任的人。",
            frame(48, 181, 650, 31),
            page,
        );
        self.button("开启邀请", ACCESS_INVITE, frame(48, 224, 149, 37), page);
        self.button("关闭邀请", ACCESS_STOP, frame(212, 224, 120, 37), page);
        self.button("显示二维码", ACCESS_QR, frame(342, 224, 112, 37), page);
        self.button(
            "审核网络请求",
            ACCESS_APPROVE,
            frame(466, 224, 232, 37),
            page,
        );
        self.text("允许同一网络的设备连接", frame(48, 302, 640, 28), page);
        self.text(
            "输入对方设备上显示的四位连接码。",
            frame(48, 337, 640, 25),
            page,
        );
        self.text("设备名称", frame(48, 377, 195, 23), page);
        self.text("四位连接码", frame(370, 377, 195, 23), page);
        let name = self.add(
            "EDIT",
            "",
            WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32,
            ACCESS_NAME,
            frame(48, 414, 301, 31),
            page,
            Typography::Body,
        );
        let pin = self.add(
            "EDIT",
            "",
            WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32 | ES_NUMBER as u32,
            ACCESS_PIN,
            frame(370, 414, 132, 31),
            page,
            Typography::Body,
        );
        SendMessageW(name, EM_SETLIMITTEXT, 80, 0);
        SendMessageW(pin, EM_SETLIMITTEXT, 4, 0);
        self.button("允许这台设备", ACCESS_ALLOW, frame(551, 414, 148, 35), page);
        let qr = Some(Page::InviteCode);
        self.button("返回本机访问", ACCESS_BACK, frame(28, 70, 130, 33), qr);
        self.button("复制邀请链接", ACCESS_QR_COPY, frame(585, 70, 139, 33), qr);
        self.add(
            "STATIC",
            "使用 PiuLink 扫描二维码，发起连接请求。",
            WS_CHILD | SS_CENTER,
            0,
            frame(48, 464, 656, 25),
            qr,
            Typography::Body,
        );
        self.initialize_authorized_devices();
        self.access_controls();
    }

    unsafe fn access_controls(&self) {
        let button = |id| GetDlgItem(self.hwnd, i32::from(id));
        let state = &self.access_state;
        let idle = self.cancellation.is_none();
        EnableWindow(button(authorized_devices::OPEN), i32::from(idle));
        let label = if state.link.is_some() {
            "复制邀请链接"
        } else if state.enabled {
            "正在准备邀请…"
        } else {
            "开启邀请"
        };
        set_text(button(ACCESS_INVITE), label);
        EnableWindow(
            button(ACCESS_INVITE),
            i32::from(idle && (state.link.is_some() || !state.enabled && state.ready)),
        );
        EnableWindow(button(ACCESS_STOP), i32::from(idle && state.enabled));
        EnableWindow(button(ACCESS_QR), i32::from(idle && state.link.is_some()));
        EnableWindow(button(ACCESS_QR_COPY), i32::from(state.link.is_some()));
        EnableWindow(button(ACCESS_ALLOW), i32::from(idle && state.ready));
        EnableWindow(
            button(ACCESS_APPROVE),
            i32::from(idle && state.approval.is_some()),
        );
    }

    unsafe fn refresh_access(&mut self, quiet: bool) {
        let acknowledgement = if quiet {
            AccessReply::Quiet
        } else {
            AccessReply::Refreshed
        };
        self.start_access(access::Command::Status, acknowledgement, "");
    }

    unsafe fn start_access(
        &mut self,
        command: access::Command,
        acknowledgement: AccessReply,
        message: &str,
    ) {
        let quiet = matches!(acknowledgement, AccessReply::Quiet);
        let Some(target) = self.local_access.clone() else {
            if !quiet {
                self.status("找不到本机安装的接收组件。");
            }
            return;
        };
        let status = if quiet { None } else { Some(message) };
        self.start_worker(status, move |cancelled| {
            let result = target.request(command, cancelled);
            if quiet && result.is_err() {
                return Ok(Work::AccessUpdated(
                    access::State::default(),
                    AccessReply::Quiet,
                ));
            }
            result.map(|state| Work::AccessUpdated(state, acknowledgement))
        });
    }

    unsafe fn load_languages(&mut self) {
        let Some(target) = self.local_access.clone() else {
            self.show_languages(None);
            return;
        };
        self.start_worker(None, move |stop| {
            let list = target
                .request(access::Command::Language, stop)
                .ok()
                .and_then(|state| state.languages);
            Ok(Work::Languages(list, false))
        });
    }

    unsafe fn show_languages(&mut self, languages: Option<access::Languages>) {
        let field = GetDlgItem(self.hwnd, HOST_LANGUAGE as i32);
        SendMessageW(field, CB_RESETCONTENT, 0, 0);
        self.languages = languages;
        if let Some(list) = &self.languages {
            for (index, item) in list.options.iter().enumerate() {
                SendMessageW(
                    field,
                    CB_ADDSTRING,
                    0,
                    wide(&item.display_name).as_ptr() as LPARAM,
                );
                if item.code.eq_ignore_ascii_case(&list.selected) {
                    SendMessageW(field, CB_SETCURSEL, index, 0);
                }
            }
        } else {
            SendMessageW(
                field,
                CB_ADDSTRING,
                0,
                wide("接收组件暂不可用").as_ptr() as LPARAM,
            );
            SendMessageW(field, CB_SETCURSEL, 0, 0);
        }
        EnableWindow(field, i32::from(self.languages.is_some()));
        set_text(
            GetDlgItem(self.hwnd, SET_HOST_LANGUAGE as i32),
            if self.languages.is_some() {
                "应用语言"
            } else {
                "重试读取"
            },
        );
    }

    unsafe fn set_host_language(&mut self) {
        let Some(list) = &self.languages else {
            self.load_languages();
            return;
        };
        let selected = SendMessageW(
            GetDlgItem(self.hwnd, HOST_LANGUAGE as i32),
            CB_GETCURSEL,
            0,
            0,
        );
        let Some(chosen) = list.options.get(selected as usize) else {
            return;
        };
        let Some(target) = self.local_access.clone() else {
            return;
        };
        let code = chosen.code.clone();
        self.started("正在应用本机服务语言…", move |stop| {
            let state = target.request(access::Command::SetLanguage(code), stop)?;
            let list = state.languages.ok_or("本机接收组件没有确认语言设置。")?;
            Ok(Work::Languages(Some(list), true))
        });
    }

    unsafe fn button(&mut self, text: &str, id: u16, bounds: Bounds, page: Option<Page>) -> HWND {
        self.add(
            "BUTTON",
            text,
            WS_TABSTOP,
            id,
            bounds,
            page,
            Typography::Body,
        )
    }

    unsafe fn combo(
        &mut self,
        id: u16,
        bounds: Bounds,
        page: Option<Page>,
        items: &[&str],
    ) -> HWND {
        let hwnd = self.add(
            "COMBOBOX",
            "",
            WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32,
            id,
            bounds,
            page,
            Typography::Body,
        );
        for item in items {
            SendMessageW(hwnd, CB_ADDSTRING, 0, wide(item).as_ptr() as LPARAM);
        }
        hwnd
    }

    unsafe fn add(
        &mut self,
        class: &str,
        value: &str,
        style: u32,
        id: u16,
        bounds: Bounds,
        page: Option<Page>,
        font: Typography,
    ) -> HWND {
        let child = CreateWindowExW(
            0,
            wide(class).as_ptr(),
            wide(value).as_ptr(),
            WS_CHILD | style,
            0,
            0,
            0,
            0,
            self.hwnd,
            id as usize as HMENU,
            GetModuleHandleW(null()),
            null(),
        );
        self.controls.push(Control {
            hwnd: child,
            bounds,
            font,
            page,
        });
        child
    }

    unsafe fn show(&mut self, page: Page) {
        self.page = page;
        set_text(
            self.heading,
            match page {
                Page::Appearance => "外观与语言",
                Page::Update => "帮助与更新",
                Page::Diagnostics => "客户端诊断",
                Page::Guide => "使用帮助",
                Page::Access => "允许连接本机",
                Page::AuthorizedDevices => "授权设备",
                Page::InviteCode => "邀请二维码",
                Page::Routes => "连接线路",
                Page::Ssh => "SSH 与 SFTP",
                Page::SshTerminal => "SSH 终端",
                Page::SshFiles => "SFTP 文件",
            },
        );
        self.layout();
    }

    unsafe fn layout(&self) {
        for control in &self.controls {
            let rect = control.bounds.rect(self.fonts.dpi);
            MoveWindow(
                control.hwnd,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                1,
            );
            let font = match control.font {
                Typography::Body => self.fonts.body,
                Typography::Title => self.fonts.title,
                Typography::Mono => GetStockObject(ANSI_FIXED_FONT) as HFONT,
            };
            SendMessageW(control.hwnd, WM_SETFONT, font as usize, 1);
            ShowWindow(
                control.hwnd,
                if control.page.is_none() || control.page == Some(self.page) {
                    SW_SHOW
                } else {
                    SW_HIDE
                },
            );
        }
        if self.ssh.is_some() {
            self.ssh_buttons();
        }
        InvalidateRect(self.hwnd, null(), 1);
    }

    unsafe fn status(&self, message: &str) {
        set_text(self.status, message);
    }

    unsafe fn started(
        &mut self,
        message: &str,
        work: impl FnOnce(&AtomicBool) -> Result<Work, String> + Send + 'static,
    ) {
        self.start_worker(Some(message), work);
    }

    unsafe fn start_worker(
        &mut self,
        message: Option<&str>,
        work: impl FnOnce(&AtomicBool) -> Result<Work, String> + Send + 'static,
    ) {
        if self.cancellation.is_some() {
            return;
        }
        let flag = Arc::new(AtomicBool::new(false));
        self.cancellation = Some(flag.clone());
        if let Some(message) = message {
            self.status(message);
            self.set_busy(true);
        }
        let sender = self.send.clone();
        let hwnd = self.hwnd as usize;
        thread::spawn(move || {
            let result = work(&flag);
            if sender.send(result).is_ok() {
                unsafe { PostMessageW(hwnd as HWND, WORKER_COMPLETE, 0, 0) };
            }
        });
    }

    unsafe fn set_busy(&self, busy: bool) {
        for id in [
            UPDATE,
            UPDATE_RESET,
            RELOAD_LOG,
            UPLOAD,
            CLEAR_LOG,
            ACCESS_REFRESH,
            SET_HOST_LANGUAGE,
        ] {
            EnableWindow(GetDlgItem(self.hwnd, id as i32), i32::from(!busy));
        }
        if matches!(self.page, Page::Access | Page::InviteCode) {
            self.access_controls();
        }
        if self.page == Page::Routes {
            self.route_buttons();
        }
        if self.page == Page::AuthorizedDevices {
            self.authorized_controls();
        }
        if self.ssh.is_some() {
            self.ssh_buttons();
        }
    }

    unsafe fn update(&mut self) {
        let Some(installed) = self.installation.as_ref() else {
            self.status("请从已安装的 PiuLink Windows 整合版检查更新。");
            return;
        };
        let installed = installed.clone();
        match &self.stage {
            UpdateStage::Ready => self.started("正在检查整合版更新…", move |flag| {
                update::check(&installed, flag).map(Work::Checked)
            }),
            UpdateStage::Available(release) => {
                let release = release.clone();
                self.started("正在准备并校验新整合安装包…", move |flag| {
                    update::prepare(&installed, &release, flag).map(Work::Downloaded)
                });
            }
            UpdateStage::Downloaded(installer) => {
                let installer = installer.clone();
                self.started("正在复核安装包…", move |flag| {
                    installer.verify(flag)?;
                    Ok(Work::Verified(installer.path))
                });
            }
        }
    }

    unsafe fn done(&mut self) {
        let Ok(result) = self.receive.try_recv() else {
            return;
        };
        self.cancellation = None;
        self.set_busy(false);
        match result {
            Ok(Work::Checked(None)) => self.status("当前已是最新版本。"),
            Ok(Work::Checked(Some(release))) => {
                self.status(&format!(
                    "可更新至 {}。完整安装包 {:.1} MiB。",
                    release.version,
                    release.bytes as f64 / 1_048_576.0
                ));
                set_text(self.update_button, "下载已确认的更新");
                self.stage = UpdateStage::Available(release);
            }
            Ok(Work::Downloaded(installer)) => {
                self.status(&format!(
                    "安装包已校验。下载 {:.1} MiB，复用 {:.1} MiB。",
                    installer.downloaded as f64 / 1_048_576.0,
                    installer.reused as f64 / 1_048_576.0
                ));
                set_text(self.update_button, "打开整合安装包");
                self.stage = UpdateStage::Downloaded(installer);
            }
            Ok(Work::Verified(path)) => self.show_result(
                system::open(self.hwnd, path.as_os_str()),
                "已打开整合安装程序。",
            ),
            Ok(Work::Logs(text)) => {
                set_text(
                    self.log_view,
                    if text.is_empty() {
                        "暂时没有日志。"
                    } else {
                        &text
                    },
                );
                self.status("");
            }
            Ok(Work::Uploaded(receipt)) => self.status(&format!("诊断已提交。报告编号 {receipt}")),
            Ok(Work::Routes(result)) => self.routes_complete(result),
            Ok(Work::AuthorizedDevices(devices, outcome)) => {
                self.authorized_complete(devices, outcome)
            }
            Ok(Work::SshPublicKey(key)) => self.copy_ssh_key(&key),
            Ok(Work::Languages(list, saved)) => {
                self.show_languages(list);
                if saved {
                    self.status("本机服务语言已应用。");
                }
            }
            Ok(Work::AccessUpdated(state, response)) => {
                let presented =
                    state.invitation_presentations != self.access_state.invitation_presentations;
                let changed = state.link != self.access_state.link;
                self.access_state = state;
                if self.page == Page::InviteCode && (presented || changed) {
                    self.close_invite_code();
                    if presented {
                        self.status("已收到邀请连接请求。");
                    } else {
                        self.status("本机邀请已更新。");
                    }
                }
                set_text(
                    GetDlgItem(self.hwnd, ACCESS_INFO as i32),
                    if self.access_state.ready {
                        "本机接收服务已就绪"
                    } else {
                        "本机接收服务尚未就绪"
                    },
                );
                self.access_controls();
                match response {
                    AccessReply::Quiet => {}
                    AccessReply::Refreshed => self.status("已刷新本机接收状态。"),
                    AccessReply::Enabled => self.status("邀请准备好后，可以复制链接或显示二维码。"),
                    AccessReply::Disabled => self.status("已关闭邀请。"),
                    AccessReply::Paired => self.status("已允许这台设备连接。"),
                    AccessReply::Approved => self.status("已允许此次网络请求。"),
                }
            }
            Err(error) => self.status(&error),
        }
        if IsWindow(self.hwnd) != 0 && self.routes.as_ref().is_some_and(|panel| panel.closing) {
            DestroyWindow(self.hwnd);
        }
        if self.authorized_requested && self.page == Page::Access && IsWindow(self.hwnd) != 0 {
            self.open_authorized_devices();
        }
    }

    unsafe fn show_result(&self, result: Result<(), String>, success: &str) {
        match result {
            Ok(()) => self.status(success),
            Err(error) => self.status(&error),
        }
    }

    unsafe fn command(&mut self, id: u16) {
        if self.page == Page::Routes {
            self.route_command(id);
            return;
        }
        if self.page == Page::AuthorizedDevices {
            self.authorized_command(id);
            return;
        }
        if self.ssh.is_some() {
            self.ssh_command(id);
            return;
        }
        match id {
            APPEARANCE_TAB => self.show(Page::Appearance),
            UPDATE_TAB => self.show(Page::Update),
            DIAGNOSTIC_TAB => {
                self.show(Page::Diagnostics);
                self.started("正在读取最近的客户端日志…", |_| logs::recent().map(Work::Logs));
            }
            GUIDE_TAB => self.show(Page::Guide),
            ACCESS_REFRESH => self.refresh_access(false),
            authorized_devices::OPEN => self.open_authorized_devices(),
            ACCESS_INVITE | ACCESS_QR_COPY => self.access_invite(),
            ACCESS_QR => self.show_invite_code(),
            ACCESS_BACK => self.close_invite_code(),
            ACCESS_STOP if confirm(self.hwnd, "关闭这台电脑当前的连接邀请？", "关闭邀请") =>
                self.start_access(access::Command::Disable, AccessReply::Disabled, "正在关闭邀请…"),
            ACCESS_ALLOW => self.access_pair(),
            ACCESS_APPROVE => self.access_approve(),
            SET_HOST_LANGUAGE => self.set_host_language(),
            CLOSE => self.close(),
            APPLY_APPEARANCE => {
                let chosen = |id| SendMessageW(GetDlgItem(self.hwnd, id), CB_GETCURSEL, 0, 0);
                let theme = match chosen(THEME as i32) { 1 => Theme::Day, 2 => Theme::Night, _ => Theme::System };
                let layout = if chosen(LAYOUT as i32) == 1 { Layout::Presets } else { Layout::Grouped };
                let appearance = Appearance { theme, layout };
                if let Err(error) = appearance.save() { self.status(&error); return; }
                self.appearance = appearance;
                self.palette = Palette::new(appearance.dark());
                self.appearance_changed = true;
                self.status("本机外观已保存。");
                InvalidateRect(self.hwnd, null(), 1);
            }
            UPDATE => self.update(),
            UPDATE_RESET => {
                self.stage = UpdateStage::Ready;
                set_text(self.update_button, "检查更新");
                self.update();
            }
            PACKAGE_MANAGER => self.show_result(system::open(self.hwnd, "ms-settings:appsfeatures"), ""),
            UNINSTALL_PACKAGE if confirm(self.hwnd, "打开 PiuLink Windows 整合版卸载程序？进行中的远控可能断开。", "卸载整合版") => {
                let result = self.installation.as_ref().ok_or("此目录没有已注册的整合版。".to_owned())
                    .and_then(|installation| system::uninstall(self.hwnd, installation));
                if result.is_ok() {
                    DestroyWindow(self.hwnd);
                    PostMessageW(self.owner, WM_CLOSE, 0, 0);
                } else {
                    self.show_result(result, "");
                }
            }
            RELOAD_LOG => self.started("正在刷新日志…", |_| logs::recent().map(Work::Logs)),
            COPY_LOG => {
                SendMessageW(self.log_view, EM_SETSEL, 0, -1);
                SendMessageW(self.log_view, WM_COPY, 0, 0);
                SendMessageW(self.log_view, EM_SETSEL, 0, 0);
                self.status("已复制当前日志。");
            }
            OPEN_LOGS => self.show_result(logs::directory().and_then(|path| {
                logs::create_log_directory(&path)?;
                system::open(self.hwnd, path.as_os_str())
            }), ""),
            CLEAR_LOG if confirm(self.hwnd, "永久删除这台电脑上的 PiuLink 客户端日志？", "清空客户端日志") => {
                self.started("正在清空日志…", |_| {
                    logs::clear()?;
                    Ok(Work::Logs(String::new()))
                });
            }
            UPLOAD if confirm(self.hwnd, "提交诊断事件摘要和你填写的描述？本机完整日志不会作为附件发送。", "提交诊断") => {
                let description = get_text(self.report_text);
                let version = self.installation.as_ref().and_then(|item| item.client_version.clone())
                    .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
                self.started("正在提交已确认的诊断摘要…", move |_| logs::upload(&version, &description).map(Work::Uploaded));
            }
            REPO => self.show_result(system::open(self.hwnd, "https://github.com/ATIpiu/PiuLink-Community"), ""),
            SUPPORT => self.show_result(system::open(self.hwnd, "https://github.com/ATIpiu/PiuLink-Community/blob/main/apps/windows-client/README.md"), ""),
            _ => {}
        }
    }

    unsafe fn close(&mut self) {
        if self.page == Page::AuthorizedDevices {
            if let Some(cancel) = &self.cancellation {
                cancel.store(true, Ordering::Release);
            }
        }
        if let (Some(panel), Some(cancel)) = (&mut self.routes, &self.cancellation) {
            cancel.store(true, Ordering::Relaxed);
            panel.closing = true;
            self.status("正在停止线路操作…");
        } else {
            DestroyWindow(self.hwnd);
        }
    }

    unsafe fn access_invite(&mut self) {
        if !confirm(
            self.hwnd,
            "收到邀请的人可以请求查看和操作桌面。请先核实收件人的身份。",
            "分享连接邀请",
        ) {
            return;
        }
        if let Some(link) = &self.access_state.link {
            let sequence = windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber();
            let applied = crate::clipboard::exchange(self.hwnd, Some(sequence), Some(link))
                .is_some_and(|snapshot| snapshot.applied);
            self.status(if applied {
                "已复制邀请链接。"
            } else {
                "暂时无法写入剪贴板，请重试。"
            });
        } else if !self.access_state.enabled {
            self.start_access(
                access::Command::Enable,
                AccessReply::Enabled,
                "正在开启邀请…",
            );
        }
    }

    unsafe fn show_invite_code(&mut self) {
        let Some(link) = &self.access_state.link else {
            return;
        };
        if !confirm(
            self.hwnd,
            "看到此二维码的人可以请求查看和操作桌面。请先核实其身份。",
            "分享连接邀请",
        ) {
            return;
        }
        match qrcode::QrCode::new(link.as_bytes()) {
            Ok(code) => {
                self.invite_code = Some(code);
                self.status("");
                self.show(Page::InviteCode);
            }
            Err(_) => self.status("无法生成邀请二维码，可以复制邀请链接。"),
        }
    }

    unsafe fn close_invite_code(&mut self) {
        self.invite_code = None;
        self.show(Page::Access);
    }

    unsafe fn access_pair(&mut self) {
        let field = GetDlgItem(self.hwnd, ACCESS_PIN as i32);
        let pin = zeroize::Zeroizing::new(get_text(field));
        let name = get_text(GetDlgItem(self.hwnd, ACCESS_NAME as i32));
        if pin.len() != 4
            || !pin.bytes().all(|byte| byte.is_ascii_digit())
            || name.trim().is_empty()
        {
            self.status("请填写设备名称和四位连接码。");
            return;
        }
        if self.cancellation.is_none() {
            set_text(field, "");
            self.start_access(
                access::Command::Pair { pin, name },
                AccessReply::Paired,
                "正在确认配对…",
            );
        }
    }

    unsafe fn access_approve(&mut self) {
        let Some(request) = &self.access_state.approval else {
            return;
        };
        let label = request
            .label
            .chars()
            .filter(|ch| {
                !ch.is_control()
                    && !('\u{202a}'..='\u{202e}').contains(ch)
                    && !('\u{2066}'..='\u{2069}').contains(ch)
            })
            .collect::<String>();
        if confirm(
            self.hwnd,
            &format!("{label}\n\n仅在确认对方身份后允许此次请求。"),
            "审核网络请求",
        ) {
            self.start_access(
                access::Command::Approve(request.id),
                AccessReply::Approved,
                "正在确认网络请求…",
            );
        }
    }

    unsafe fn paint(&self) {
        let mut paint = PAINTSTRUCT::default();
        let context = BeginPaint(self.hwnd, &mut paint);
        FillRect(context, &paint.rcPaint, self.palette.background_brush);
        style::rounded(
            context,
            Bounds::new(28, 117, WIDTH - 56, 386).rect(self.fonts.dpi),
            16 * self.fonts.dpi / 96,
            self.palette.card,
            Some(self.palette.border),
        );
        if let Some(code) = &self.invite_code {
            draw_invite_code(context, self.fonts.dpi, code);
        }
        EndPaint(self.hwnd, &paint);
    }
}

impl Drop for Dialog {
    fn drop(&mut self) {
        if let Some(flag) = &self.cancellation {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<Dialog>;
    if let Some(dialog) = state
        .as_ref()
        .and_then(|dialog| dialog.try_borrow_mut().ok())
    {
        let mut dialog = dialog;
        match message {
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                dialog.paint();
                return 0;
            }
            WM_COMMAND if lparam != 0 && (wparam >> 16) as u32 == BN_CLICKED => {
                dialog.command(wparam as u16);
                return 0;
            }
            WM_COMMAND
                if wparam as u16 == routes::LIST && (wparam >> 16) as u32 == LBN_SELCHANGE =>
            {
                dialog.route_selection_changed();
                return 0;
            }
            WM_COMMAND
                if wparam as u16 == authorized_devices::LIST
                    && (wparam >> 16) as u32 == LBN_SELCHANGE =>
            {
                dialog.authorized_controls();
                return 0;
            }
            WM_CLOSE => {
                dialog.close();
                return 0;
            }
            WORKER_COMPLETE => {
                dialog.done();
                return 0;
            }
            WM_TIMER
                if wparam == ACCESS_TIMER
                    && matches!(dialog.page, Page::Access | Page::InviteCode) =>
            {
                dialog.refresh_access(true);
                return 0;
            }
            WM_TIMER if wparam == ssh::TIMER && dialog.ssh.is_some() => {
                dialog.poll_ssh();
                return 0;
            }
            WM_COMMAND
                if wparam as u16 == ssh::FILE_LIST && (wparam >> 16) as u32 == LBN_SELCHANGE =>
            {
                dialog.ssh_buttons();
                return 0;
            }
            WM_COMMAND
                if wparam as u16 == ssh::FILE_LIST && (wparam >> 16) as u32 == LBN_DBLCLK =>
            {
                dialog.open_ssh_selection();
                return 0;
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                let child = lparam as HWND;
                let is_card = child != dialog.heading && child != dialog.status;
                let dc = wparam as HDC;
                SetTextColor(dc, dialog.palette.text);
                SetBkColor(
                    dc,
                    if is_card {
                        dialog.palette.card
                    } else {
                        dialog.palette.background
                    },
                );
                return if is_card {
                    dialog.palette.card_brush
                } else {
                    dialog.palette.background_brush
                } as isize;
            }
            WM_DPICHANGED => {
                let rect = &*(lparam as *const RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                let current_fonts = Fonts::new((wparam as u16).max(96) as i32);
                let old = std::mem::replace(&mut dialog.fonts, current_fonts);
                dialog.layout();
                drop(old);
                return 0;
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}

unsafe fn draw_invite_code(context: HDC, dpi: i32, code: &qrcode::QrCode) {
    const QUIET_MODULES: i32 = 4;
    let count = code.width();
    let side = count as i32 + 2 * QUIET_MODULES;
    let module = (309 * dpi / 96 / side).max(1);
    let size = module * side;
    let left = (WIDTH * dpi / 96 - size) / 2;
    let top = 132 * dpi / 96 + (309 * dpi / 96 - size) / 2;
    let white = GetStockObject(WHITE_BRUSH) as HBRUSH;
    let black = GetStockObject(BLACK_BRUSH) as HBRUSH;
    FillRect(
        context,
        &RECT {
            left,
            top,
            right: left + size,
            bottom: top + size,
        },
        white,
    );
    let inside_left = left + QUIET_MODULES * module;
    let inside_top = top + QUIET_MODULES * module;
    for y in 0..count {
        let mut x = 0;
        let row = inside_top + y as i32 * module;
        while x < count {
            if code[(x, y)] == qrcode::Color::Light {
                x += 1;
                continue;
            }
            let start = x;
            while x < count && code[(x, y)] == qrcode::Color::Dark {
                x += 1;
            }
            FillRect(
                context,
                &RECT {
                    left: inside_left + start as i32 * module,
                    top: row,
                    right: inside_left + x as i32 * module,
                    bottom: row + module,
                },
                black,
            );
        }
    }
}

unsafe fn set_text(child: HWND, value: &str) {
    SetWindowTextW(child, wide(value).as_ptr());
}

unsafe fn get_text(child: HWND) -> String {
    let mut value = [0; 501];
    let length = GetWindowTextW(child, value.as_mut_ptr(), value.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&value[..length])
}

unsafe fn confirm(owner: HWND, message: &str, title: &str) -> bool {
    MessageBoxW(
        owner,
        wide(message).as_ptr(),
        wide(title).as_ptr(),
        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
    ) == IDYES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_every_qr_module_and_four_module_border_at_windows_dpi_scales() {
        let code = qrcode::QrCode::new(b"piulink:test").unwrap();
        assert_eq!(code.width(), 21);
        unsafe {
            let context = CreateCompatibleDC(null_mut());
            let bitmap = CreateBitmap(1600, 900, 1, 1, null());
            assert!(!context.is_null() && !bitmap.is_null());
            let previous = SelectObject(context, bitmap);
            assert!(!previous.is_null());
            for (dpi, module, left, top) in [(96, 10, 231, 141), (144, 15, 346, 212)] {
                draw_invite_code(context, dpi, &code);
                for row in 0..29 {
                    for column in 0..29 {
                        let dark = (4..25).contains(&row)
                            && (4..25).contains(&column)
                            && code[((column - 4) as usize, (row - 4) as usize)]
                                == qrcode::Color::Dark;
                        let actual = GetPixel(
                            context,
                            left + column * module + module / 2,
                            top + row * module + module / 2,
                        );
                        assert_eq!(actual, if dark { 0 } else { 0x00ff_ffff });
                    }
                }
            }
            SelectObject(context, previous);
            DeleteObject(bitmap);
            DeleteDC(context);
        }
    }
}
