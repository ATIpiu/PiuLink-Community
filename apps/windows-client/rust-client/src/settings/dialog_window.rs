use super::chrome::*;
use super::dialog::Dialog;
use super::system::{wide, Appearance, Layout, Theme};
use super::{
    access, authorized_devices, logs, routes, ssh, system,
    APPEARANCE_CHANGED,
};
use crate::commands::Device;
use crate::window_style::{self as style, Fonts};
use std::{
    cell::RefCell,
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::DRAWITEMSTRUCT,
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{EnableWindow, SetFocus, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};

pub(crate) unsafe fn open(owner: HWND, executable: &Path) -> Result<(), String> {
    open_panel(owner, executable, Page::Appearance, Context::Settings).map(|_| ())
}

pub(crate) unsafe fn open_local_access(owner: HWND, executable: &Path) -> Result<(), String> {
    open_panel(owner, executable, Page::Access, Context::Settings).map(|_| ())
}

pub(super) unsafe fn open_panel(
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
    let dialog = Dialog::new(hwnd, owner, executable, dpi, page, context);
    let chrome = dialog.chrome.clone();
    let dark = dialog.appearance.dark();
    let colors = chrome.borrow().palette.colors;
    style::apply_caption(hwnd, colors, dark);

    let state = Box::new(WindowState {
        dialog: RefCell::new(dialog),
        chrome,
    });
    SetWindowLongPtrW(
        hwnd,
        GWLP_USERDATA,
        (&*state as *const WindowState) as isize,
    );
    style::popovers::animate_modal_entrance(hwnd);
    {
        let mut dlg = state.dialog.borrow_mut();
        dlg.show(page);
        match page {
            Page::Access => {
                dlg.refresh_access(false);
                SetTimer(hwnd, ACCESS_TIMER, 1800, None);
            }
            Page::Routes => dlg.load_routes(),
            Page::Ssh => {
                dlg.load_ssh_fields();
                SetTimer(hwnd, ssh::TIMER, 50, None);
            }
            _ => dlg.load_languages(),
        }
    }
    EnableWindow(owner, 0);
    ShowWindow(hwnd, SW_SHOWNORMAL);
    SetFocus(GetDlgItem(
        hwnd,
        match page {
            Page::Access => ACCESS_INVITE,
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
    if state.dialog.borrow().appearance_changed {
        PostMessageW(owner, APPEARANCE_CHANGED, 0, 0);
    }
    let routes = state.dialog.borrow_mut().routes.take();
    Ok(routes.and_then(|panel| panel.applied))
}

impl Dialog {
    pub(super) unsafe fn command(&mut self, id: u16) {
        if self.page == Page::Routes {
            self.route_command(id);
            return;
        }
        let is_tab = matches!(
            id,
            APPEARANCE_TAB | ACCESS_TAB | UPDATE_TAB | DIAGNOSTIC_TAB | GUIDE_TAB
        );
        if self.page == Page::AuthorizedDevices && (!is_tab || self.cancellation.is_some()) {
            self.authorized_command(id);
            return;
        }
        if self.ssh.is_some() {
            self.ssh_command(id);
            return;
        }
        match id {
            APPEARANCE_TAB => {
                self.show(Page::Appearance);
                if self.languages.is_none() && self.cancellation.is_none() {
                    self.load_languages();
                }
            }
            ACCESS_TAB => {
                self.show(Page::Access);
                SetTimer(self.hwnd, ACCESS_TIMER, 1800, None);
                self.refresh_access(false);
            }
            UPDATE_TAB => {
                if self.installation.is_none() {
                    self.installation = system::installation(&self.executable);
                    self.refresh_version_label();
                }
                self.show(Page::Update);
            }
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
            ACCESS_STOP if confirm(self.hwnd, "关闭这台电脑当前的连接邀请？", "关闭邀请") => {
                self.start_access(
                    access::Command::Disable,
                    AccessReply::Disabled,
                    "正在关闭邀请…",
                )
            }
            ACCESS_APPROVE => self.access_approve(),
            SET_HOST_LANGUAGE => self.set_host_language(),
            CLOSE => self.close(),
            APPLY_APPEARANCE => {
                let chosen = |id| SendMessageW(GetDlgItem(self.hwnd, id), CB_GETCURSEL, 0, 0);
                let theme = match chosen(THEME as i32) {
                    1 => Theme::Day,
                    2 => Theme::Night,
                    _ => Theme::System,
                };
                let layout = if chosen(LAYOUT as i32) == 1 {
                    Layout::Presets
                } else {
                    Layout::Grouped
                };
                let appearance = Appearance { theme, layout };
                if let Err(error) = appearance.save() {
                    self.status(&error);
                    return;
                }
                self.appearance = appearance;
                let new_palette = Palette::new(appearance.dark());
                let colors = new_palette.colors;
                if let Ok(mut ch) = self.chrome.try_borrow_mut() {
                    ch.palette = new_palette;
                }
                style::apply_caption(self.hwnd, colors, appearance.dark());
                self.appearance_changed = true;
                self.status("本机外观已保存。");
                RedrawWindow(
                    self.hwnd,
                    null(),
                    null_mut(),
                    RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
                );
            }
            UPDATE => self.update(),
            UPDATE_RESET => {
                self.stage = UpdateStage::Ready;
                set_text(self.update_button, "检查更新");
                self.update();
            }
            PACKAGE_MANAGER => {
                self.show_result(system::open(self.hwnd, "ms-settings:appsfeatures"), "")
            }
            UNINSTALL_PACKAGE
                if confirm(
                    self.hwnd,
                    "打开 PiuLink Windows 整合版卸载程序？进行中的远控可能断开。",
                    "卸载整合版",
                ) =>
            {
                let result = self
                    .installation
                    .as_ref()
                    .ok_or("此目录没有已注册的整合版。".to_owned())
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
                let text = get_text_large(self.log_view);
                if !self.logs_has_real_content || text.trim().is_empty() {
                    self.status("当前没有可复制的日志。");
                } else if crate::clipboard::write_local_text(self.hwnd, &text) {
                    self.status("已复制当前日志。");
                } else {
                    self.status("暂时无法写入剪贴板，请重试。");
                }
            }
            OPEN_LOGS => self.show_result(
                logs::directory().and_then(|path| {
                    logs::create_log_directory(&path)?;
                    system::open(self.hwnd, path.as_os_str())
                }),
                "",
            ),
            CLEAR_LOG
                if confirm(
                    self.hwnd,
                    "永久删除这台电脑上的 PiuLink 客户端日志？",
                    "清空客户端日志",
                ) =>
            {
                self.started("正在清空日志…", |_| {
                    logs::clear()?;
                    Ok(Work::Logs(String::new()))
                });
            }
            UPLOAD
                if confirm(
                    self.hwnd,
                    "提交诊断事件摘要和你填写的描述？本机完整日志不会作为附件发送。",
                    "提交诊断",
                ) =>
            {
                let description = get_text(self.report_text);
                let version = self
                    .installation
                    .as_ref()
                    .and_then(|item| item.client_version.clone())
                    .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
                self.upload_in_flight = true;
                super::dialog::set_last_diag_upload_status("诊断摘要正在后台提交中…");
                self.started("正在提交已确认的诊断摘要…", move |_| {
                    let res = logs::upload(&version, &description);
                    match &res {
                        Ok(receipt) => super::dialog::set_last_diag_upload_status(format!(
                            "最近一次诊断已提交，报告编号：{receipt}"
                        )),
                        Err(err) => super::dialog::set_last_diag_upload_status(format!(
                            "最近一次诊断提交失败：{err}"
                        )),
                    }
                    res.map(Work::Uploaded)
                });
            }
            REPO => self.show_result(
                system::open(self.hwnd, "https://github.com/ATIpiu/PiuLink-Community"),
                "",
            ),
            SUPPORT => self.show_result(
                system::open(
                    self.hwnd,
                    "https://github.com/ATIpiu/PiuLink-Community/blob/main/apps/windows-client/README.md",
                ),
                "",
            ),
            _ => {}
        }
    }

}

pub(super) unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const WindowState;
    if let Some(state) = state.as_ref() {
        match message {
            WM_ERASEBKGND => return 1,
            WM_NCACTIVATE => {
                if let Ok(ch) = state.chrome.try_borrow() {
                    style::apply_caption_border(hwnd, ch.palette.colors, wparam != 0);
                }
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => {
                if let Ok(ch) = state.chrome.try_borrow() {
                    return ch.control_color(message, wparam as HDC, lparam as HWND) as isize;
                }
            }
            _ => {}
        }
        if let Ok(mut dialog) = state.dialog.try_borrow_mut() {
            match message {
                WM_PAINT => {
                    dialog.paint();
                    return 0;
                }
                WM_DRAWITEM => {
                    if dialog.draw_button(&*(lparam as *const DRAWITEMSTRUCT)) {
                        return 1;
                    }
                }
                WM_COMMAND if lparam != 0 && (wparam >> 16) as u32 == BN_CLICKED => {
                    dialog.command(wparam as u16);
                    // A nested confirmation can dispatch the worker notification while this borrow is held.
                    if IsWindow(hwnd) != 0 && dialog.cancellation.is_some() {
                        PostMessageW(hwnd, WORKER_COMPLETE, 0, 0);
                    }
                    return 0;
                }
                WM_COMMAND
                    if matches!(wparam as u16, THEME | LAYOUT | HOST_LANGUAGE)
                        && (wparam >> 16) as u32 == CBN_SELCHANGE =>
                {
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
                WM_TIMER if wparam == RAIL_ANIM_TIMER => {
                    dialog.tick_rail_spring();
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
                    if wparam as u16 == ssh::FILE_LIST
                        && (wparam >> 16) as u32 == LBN_SELCHANGE =>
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
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}
