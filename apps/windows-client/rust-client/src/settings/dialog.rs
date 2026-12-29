use super::chrome::*;
use super::system::{wide, Appearance, Installation};
use super::{
    access, routes, ssh, system, update,
};
use crate::window_style::{self as style, Bounds, Fonts, FrameClock, Spring};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    thread,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::EM_SETLIMITTEXT,
        Input::KeyboardAndMouse::EnableWindow,
        WindowsAndMessaging::*,
    },
};

static LAST_DIAG_UPLOAD_STATUS: OnceLock<Mutex<Option<String>>> = OnceLock::new();

pub(super) fn set_last_diag_upload_status(message: impl Into<String>) {
    let lock = LAST_DIAG_UPLOAD_STATUS.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(message.into());
    }
}

pub(super) fn last_diag_upload_status() -> Option<String> {
    let lock = LAST_DIAG_UPLOAD_STATUS.get_or_init(|| Mutex::new(None));
    lock.lock().ok().and_then(|guard| guard.clone())
}

type PendingWork = (
    String,
    Box<dyn FnOnce(&AtomicBool) -> Result<Work, String> + Send>,
);

pub(super) struct Dialog {
    pub(super) hwnd: HWND,
    pub(super) owner: HWND,
    pub(super) executable: PathBuf,
    pub(super) controls: Vec<Control>,
    pub(super) fonts: Fonts,
    pub(super) chrome: Rc<RefCell<SharedChrome>>,
    pub(super) appearance: Appearance,
    pub(super) appearance_changed: bool,
    pub(super) page: Page,
    pub(super) rail_pill_y: Spring,
    pub(super) anim_clock: FrameClock,
    pub(super) pending_copy_invite: bool,
    pub(super) pending_show_qr: bool,
    pub(super) heading: HWND,
    pub(super) status: HWND,
    pub(super) log_view: HWND,
    pub(super) report_text: HWND,
    pub(super) version_label: HWND,
    pub(super) update_button: HWND,
    pub(super) installation: Option<Installation>,
    pub(super) local_access: Option<access::Target>,
    pub(super) access_state: access::State,
    pub(super) authorized_devices: Vec<access::AuthorizedDevice>,
    pub(super) authorized_requested: bool,
    pub(super) languages: Option<access::Languages>,
    pub(super) invite_code: Option<qrcode::QrCode>,
    pub(super) routes: Option<routes::Panel>,
    pub(super) ssh: Option<Box<ssh::Panel>>,
    pub(super) stage: UpdateStage,
    pub(super) cancellation: Option<Arc<AtomicBool>>,
    pub(super) worker_is_quiet: bool,
    pub(super) upload_in_flight: bool,
    pub(super) logs_has_real_content: bool,
    pub(super) pending_work: Option<PendingWork>,
    pub(super) worker_start_clipboard_seq: Option<u32>,
    pub(super) send: mpsc::Sender<Result<Work, String>>,
    pub(super) receive: mpsc::Receiver<Result<Work, String>>,
}

impl Dialog {
    pub(super) unsafe fn new(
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
        let chrome = Rc::new(RefCell::new(SharedChrome {
            palette: Palette::new(appearance.dark()),
            heading: null_mut(),
            status: null_mut(),
            has_sidebar: routes.is_none() && ssh.is_none() && page != Page::InviteCode,
            is_qr_page: page == Page::InviteCode,
            controls: Vec::new(),
        }));
        let mut dialog = Self {
            hwnd,
            owner,
            executable: executable.to_path_buf(),
            controls: Vec::new(),
            fonts: Fonts::new(dpi),
            chrome,
            appearance,
            appearance_changed: false,
            page,
            rail_pill_y: Spring::new(tab_target_y(page)),
            anim_clock: FrameClock::new(),
            pending_copy_invite: false,
            pending_show_qr: false,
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
            worker_is_quiet: false,
            upload_in_flight: false,
            logs_has_real_content: false,
            pending_work: None,
            worker_start_clipboard_seq: None,
            send,
            receive,
        };
        dialog.initialize();
        dialog.sync_chrome_meta();
        dialog
    }

    pub(super) fn has_sidebar(&self) -> bool {
        self.routes.is_none() && self.ssh.is_none() && self.page != Page::InviteCode
    }

    pub(super) fn sync_chrome_meta(&self) {
        if let Ok(mut ch) = self.chrome.try_borrow_mut() {
            ch.heading = self.heading;
            ch.status = self.status;
            ch.has_sidebar = self.has_sidebar();
            ch.is_qr_page = self.page == Page::InviteCode;
            ch.controls = self
                .controls
                .iter()
                .map(|c| ChromeMeta {
                    hwnd: c.hwnd,
                    y: c.bounds.y,
                    muted: c.font == Typography::SmallMuted,
                    in_field: c.capsule.is_some(),
                })
                .collect();
        }
    }

    pub(super) unsafe fn initialize(&mut self) {
        let label = Bounds::new;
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
            Typography::SmallMuted,
        );
        self.button("关闭", CLOSE, label(624, 528, 100, 36), None);
        match self.page {
            Page::Routes => return self.initialize_routes(),
            Page::Ssh => return self.initialize_ssh(),
            _ => {}
        }
        for (index, (title, id)) in [
            ("通用与外观", APPEARANCE_TAB),
            ("本机被控准入", ACCESS_TAB),
            ("版本与更新", UPDATE_TAB),
            ("诊断与日志", DIAGNOSTIC_TAB),
            ("使用说明", GUIDE_TAB),
        ]
        .into_iter()
        .enumerate()
        {
            self.button(
                title,
                id,
                label(14, 72 + index as i32 * 43, RAIL_WIDTH - 28, 36),
                None,
            );
        }

        let appearance = Some(Page::Appearance);
        self.section("界面外观", label(240, 88, 220, 20), appearance);
        self.text("主题配色", label(240, 124, 160, 24), appearance);
        let theme = self.combo(
            THEME,
            label(448, 117, 256, 160),
            appearance,
            &["跟随 Windows", "日间 · 冰霜", "夜间 · 冰晶"],
        );
        SendMessageW(theme, CB_SETCURSEL, self.appearance.theme as usize, 0);
        self.text("画质工作台布局", label(240, 168, 160, 24), appearance);
        let layout = self.combo(
            LAYOUT,
            label(448, 161, 256, 130),
            appearance,
            &["分组列表", "直接选档"],
        );
        SendMessageW(layout, CB_SETCURSEL, self.appearance.layout as usize, 0);
        self.button(
            "应用外观",
            APPLY_APPEARANCE,
            label(580, 208, 124, 34),
            appearance,
        );
        self.section("本机服务", label(240, 282, 220, 20), appearance);
        self.text("接收端状态语言", label(240, 322, 140, 24), appearance);
        let host_language = self.combo(
            HOST_LANGUAGE,
            label(390, 316, 192, 164),
            appearance,
            &["正在读取…"],
        );
        SendMessageW(host_language, CB_SETCURSEL, 0, 0);
        self.button(
            "应用语言",
            SET_HOST_LANGUAGE,
            label(592, 316, 112, 34),
            appearance,
        );
        EnableWindow(host_language, 0);

        let updates = Some(Page::Update);
        self.section("版本状态", label(240, 88, 220, 20), updates);
        self.version_label = self.add(
            "STATIC",
            "",
            0,
            0,
            label(240, 118, 464, 24),
            updates,
            Typography::Emphasis,
        );
        self.refresh_version_label();
        self.muted(
            "自动复用本地已有组件，仅增量下载变更内容",
            label(240, 148, 464, 22),
            updates,
        );
        self.update_button = self.button("检查更新", UPDATE, label(240, 192, 148, 36), updates);
        self.button("重新检查", UPDATE_RESET, label(398, 192, 112, 36), updates);
        self.section("安装与卸载", label(240, 282, 220, 20), updates);
        self.muted(
            "通过系统应用设置修复或卸载整合端组件",
            label(240, 312, 464, 22),
            updates,
        );
        self.button(
            "管理已安装应用",
            PACKAGE_MANAGER,
            label(240, 348, 144, 34),
            updates,
        );
        self.button(
            "打开卸载程序…",
            UNINSTALL_PACKAGE,
            label(396, 348, 140, 34),
            updates,
        );

        let diagnostics = Some(Page::Diagnostics);
        self.section("客户端日志", label(240, 88, 220, 20), diagnostics);
        self.log_view = self.boxed_multiline_edit(
            0,
            ES_READONLY as u32,
            label(240, 116, 464, 178),
            diagnostics,
            Typography::Body,
        );
        for (index, (title, id)) in [
            ("刷新日志", RELOAD_LOG),
            ("复制日志", COPY_LOG),
            ("日志目录", OPEN_LOGS),
            ("清空日志", CLEAR_LOG),
        ]
        .into_iter()
        .enumerate()
        {
            self.button(
                title,
                id,
                label(240 + index as i32 * 118, 304, 110, 32),
                diagnostics,
            );
        }
        self.section("提交诊断摘要", label(240, 378, 240, 20), diagnostics);
        self.muted(
            "仅上传脱敏事件摘要与问题描述，不附带完整原始日志",
            label(240, 404, 464, 20),
            diagnostics,
        );
        self.report_text = self.edit_capsule(0, label(240, 434, 326, 34), 0, diagnostics);
        SendMessageW(self.report_text, EM_SETLIMITTEXT, 500, 0);
        self.button(
            "提交摘要…",
            UPLOAD,
            label(578, 434, 126, 34),
            diagnostics,
        );

        let guide = Some(Page::Guide);
        self.section("三步连接远端电脑", label(240, 88, 260, 20), guide);
        self.text(
            "1. 在首页「这台电脑」一键复制本机连接码，或弹出二维码给对方扫描",
            label(240, 124, 464, 24),
            guide,
        );
        self.text(
            "2. 控制端粘贴连接码或局域网自动发现电脑，核对身份后授权",
            label(240, 162, 464, 24),
            guide,
        );
        self.text(
            "3. 点击「进入桌面」开始串流，顶部控制栏可随时调画质或断开",
            label(240, 200, 464, 24),
            guide,
        );
        self.muted(
            "串流快捷键：Ctrl+Alt+Shift+Q 断开 · +X 全屏 · +Z 释放鼠标 · +S 性能统计",
            label(240, 244, 464, 24),
            guide,
        );
        self.section("文档与支持", label(240, 330, 220, 20), guide);
        self.button("项目主页", REPO, label(240, 366, 132, 36), guide);
        self.button("使用说明", SUPPORT, label(384, 366, 132, 36), guide);

        self.initialize_access();
    }

    pub(super) unsafe fn refresh_version_label(&self) {
        if self.version_label.is_null() {
            return;
        }
        let version = self
            .installation
            .as_ref()
            .map(|item| format!("当前 Windows 整合版  {}", item.version))
            .unwrap_or_else(|| "未在此目录找到已注册的 PiuLink Windows 整合版。".to_owned());
        set_text(self.version_label, &version);
    }

    pub(super) unsafe fn text(&mut self, text: &str, bounds: Bounds, page: Option<Page>) -> HWND {
        self.add("STATIC", text, 0, 0, bounds, page, Typography::Body)
    }

    pub(super) unsafe fn section(&mut self, text: &str, bounds: Bounds, page: Option<Page>) -> HWND {
        self.add("STATIC", text, 0, 0, bounds, page, Typography::Section)
    }

    pub(super) unsafe fn muted(&mut self, text: &str, bounds: Bounds, page: Option<Page>) -> HWND {
        self.add("STATIC", text, 0, 0, bounds, page, Typography::SmallMuted)
    }

    pub(super) unsafe fn edit_capsule(
        &mut self,
        id: u16,
        capsule: Bounds,
        extra_style: u32,
        page: Option<Page>,
    ) -> HWND {
        let inner_h = 20.min(capsule.h.saturating_sub(6)).max(14);
        let inner = Bounds::new(
            capsule.x + 12,
            capsule.y + (capsule.h - inner_h) / 2,
            (capsule.w - 24).max(16),
            inner_h,
        );
        let hwnd = self.add(
            "EDIT",
            "",
            WS_TABSTOP | ES_AUTOHSCROLL as u32 | extra_style,
            id,
            inner,
            page,
            Typography::Body,
        );
        if let Some(ctrl) = self.controls.last_mut() {
            ctrl.capsule = Some((capsule, true));
        }
        hwnd
    }

    pub(super) unsafe fn boxed_list(
        &mut self,
        id: u16,
        box_bounds: Bounds,
        page: Option<Page>,
    ) -> HWND {
        let inner = box_bounds.inset(8, 6);
        let hwnd = self.add(
            "LISTBOX",
            "",
            WS_VSCROLL | WS_TABSTOP | (LBS_NOTIFY | LBS_NOINTEGRALHEIGHT) as u32,
            id,
            inner,
            page,
            Typography::Body,
        );
        if let Some(ctrl) = self.controls.last_mut() {
            ctrl.capsule = Some((box_bounds, false));
        }
        hwnd
    }

    pub(super) unsafe fn boxed_multiline_edit(
        &mut self,
        id: u16,
        extra_style: u32,
        box_bounds: Bounds,
        page: Option<Page>,
        font: Typography,
    ) -> HWND {
        let inner = box_bounds.inset(10, 8);
        let hwnd = self.add(
            "EDIT",
            "",
            WS_TABSTOP
                | WS_VSCROLL
                | ES_MULTILINE as u32
                | ES_AUTOVSCROLL as u32
                | extra_style,
            id,
            inner,
            page,
            font,
        );
        if let Some(ctrl) = self.controls.last_mut() {
            ctrl.capsule = Some((box_bounds, false));
        }
        hwnd
    }

    pub(super) unsafe fn button(&mut self, text: &str, id: u16, bounds: Bounds, page: Option<Page>) -> HWND {
        self.add(
            "BUTTON",
            text,
            WS_TABSTOP | BS_OWNERDRAW as u32,
            id,
            bounds,
            page,
            Typography::Body,
        )
    }

    pub(super) unsafe fn combo(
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

    pub(super) unsafe fn add(
        &mut self,
        class: &str,
        value: &str,
        style_flags: u32,
        id: u16,
        bounds: Bounds,
        page: Option<Page>,
        font: Typography,
    ) -> HWND {
        let child = CreateWindowExW(
            0,
            wide(class).as_ptr(),
            wide(value).as_ptr(),
            WS_CHILD | style_flags,
            0,
            0,
            0,
            0,
            self.hwnd,
            id as usize as HMENU,
            GetModuleHandleW(null()),
            null(),
        );
        style::controls::subclass_any_control(child);
        self.controls.push(Control {
            hwnd: child,
            id,
            bounds,
            capsule: None,
            font,
            page,
        });
        child
    }

    pub(super) unsafe fn show(&mut self, page: Page) {
        self.page = page;
        let target_y = tab_target_y(page);
        if self.has_sidebar() && IsWindowVisible(self.hwnd) != 0 && style::animations_enabled() {
            self.rail_pill_y.set_target(target_y);
            self.anim_clock.reset();
            SetTimer(self.hwnd, RAIL_ANIM_TIMER, 8, None);
        } else {
            self.rail_pill_y.snap(target_y);
        }
        set_text(
            self.heading,
            match page {
                Page::Appearance => "通用与外观",
                Page::Update => "版本与更新",
                Page::Diagnostics => "诊断与日志",
                Page::Guide => "使用说明",
                Page::Access => "本机被控准入",
                Page::AuthorizedDevices => "授权设备",
                Page::InviteCode => "扫码连接此电脑",
                Page::Routes => "连接线路",
                Page::Ssh => "SSH 与 SFTP",
                Page::SshTerminal => "SSH 终端",
                Page::SshFiles => "SFTP 文件",
            },
        );
        self.sync_chrome_meta();
        self.layout();
    }

    pub(super) unsafe fn tick_rail_spring(&mut self) {
        let dt = self.anim_clock.dt();
        let moving = self.rail_pill_y.step(dt, 440.0, 30.0);
        let band = Bounds::new(10, 66, RAIL_WIDTH - 20, 224).rect(self.fonts.dpi);
        RedrawWindow(
            self.hwnd,
            &band,
            null_mut(),
            RDW_INVALIDATE | RDW_ALLCHILDREN,
        );
        if !moving {
            KillTimer(self.hwnd, RAIL_ANIM_TIMER);
        }
    }

    pub(super) unsafe fn layout(&self) {
        let sidebar = self.has_sidebar();
        let qr_page = self.page == Page::InviteCode;
        for control in &self.controls {
            let is_tab = matches!(
                control.id,
                APPEARANCE_TAB | ACCESS_TAB | UPDATE_TAB | DIAGNOSTIC_TAB | GUIDE_TAB
            );
            let bounds = if control.hwnd == self.heading {
                if sidebar {
                    Bounds::new(220, 20, 276, 38)
                } else if qr_page {
                    Bounds::new(208, 78, 336, 34)
                } else {
                    Bounds::new(28, 18, 570, 40)
                }
            } else if control.hwnd == self.status {
                if sidebar {
                    Bounds::new(220, 524, 504, 38)
                } else if qr_page {
                    Bounds::new(196, 524, 360, 34)
                } else {
                    Bounds::new(28, 522, 570, 46)
                }
            } else if control.id == CLOSE {
                if sidebar {
                    Bounds::new(14, 524, RAIL_WIDTH - 28, 36)
                } else {
                    Bounds::new(624, 528, 100, 36)
                }
            } else {
                control.bounds
            };
            let rect = bounds.rect(self.fonts.dpi);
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
                Typography::Section => self.fonts.section,
                Typography::Emphasis => self.fonts.emphasis,
                Typography::SmallMuted => self.fonts.small,
                Typography::Title => self.fonts.title,
                Typography::Mono => GetStockObject(ANSI_FIXED_FONT) as HFONT,
            };
            SendMessageW(control.hwnd, WM_SETFONT, font as usize, 1);
            let visible = if is_tab {
                sidebar
            } else if control.id == CLOSE && qr_page {
                false
            } else {
                control.page.is_none() || control.page == Some(self.page)
            };
            ShowWindow(control.hwnd, if visible { SW_SHOW } else { SW_HIDE });
        }
        if self.ssh.is_some() {
            self.ssh_buttons();
        }
        RedrawWindow(
            self.hwnd,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ALLCHILDREN,
        );
    }

    pub(super) unsafe fn status(&self, message: &str) {
        set_text(self.status, message);
    }

    pub(super) unsafe fn started(
        &mut self,
        message: &str,
        work: impl FnOnce(&AtomicBool) -> Result<Work, String> + Send + 'static,
    ) {
        self.start_worker(Some(message), work);
    }

    pub(super) unsafe fn start_worker(
        &mut self,
        message: Option<&str>,
        work: impl FnOnce(&AtomicBool) -> Result<Work, String> + Send + 'static,
    ) {
        if let Some(active_cancel) = &self.cancellation {
            if let Some(msg) = message {
                if self.worker_is_quiet {
                    active_cancel.store(true, Ordering::Release);
                    self.pending_work = Some((msg.to_owned(), Box::new(work)));
                    self.status(msg);
                    self.set_busy(true);
                } else {
                    self.status("请等待当前操作完成后再试。");
                }
            }
            return;
        }
        let flag = Arc::new(AtomicBool::new(false));
        self.cancellation = Some(flag.clone());
        self.worker_is_quiet = message.is_none();
        self.worker_start_clipboard_seq = Some(crate::clipboard::sequence_number());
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

    pub(super) unsafe fn set_busy(&self, busy: bool) {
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

    pub(super) unsafe fn update(&mut self) {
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
                    let file = installer.verified_handle(flag)?;
                    Ok(Work::Verified(installer.path, file))
                });
            }
        }
    }


    pub(super) unsafe fn done(&mut self) {
        let Ok(result) = self.receive.try_recv() else {
            return;
        };
        let start_clipboard_seq = self.worker_start_clipboard_seq.take();
        self.cancellation = None;
        self.worker_is_quiet = false;
        self.upload_in_flight = false;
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
            Ok(Work::Verified(path, _file)) => {
                let result = system::open(self.hwnd, path.as_os_str());
                if result.is_ok() {
                    DestroyWindow(self.hwnd);
                    PostMessageW(self.owner, WM_CLOSE, 0, 0);
                } else {
                    self.show_result(result, "");
                }
            }
            Ok(Work::Logs(text)) => {
                self.logs_has_real_content = !text.trim().is_empty();
                set_text(
                    self.log_view,
                    if text.trim().is_empty() {
                        "暂时没有日志。"
                    } else {
                        &text
                    },
                );
                if let Some(last) = last_diag_upload_status() {
                    self.status(&last);
                } else {
                    self.status("");
                }
            }
            Ok(Work::Uploaded(receipt)) => {
                let outcome = crate::clipboard::write_local_text_if_unchanged(
                    self.hwnd,
                    start_clipboard_seq,
                    &receipt,
                );
                self.status(&match outcome {
                    crate::clipboard::AutoCopyOutcome::Copied => {
                        format!("诊断已提交，已复制报告编号：{receipt}")
                    }
                    crate::clipboard::AutoCopyOutcome::SkippedChanged => {
                        format!("诊断已提交，报告编号：{receipt}（剪贴板已更新，未自动覆盖）")
                    }
                    crate::clipboard::AutoCopyOutcome::Failed => {
                        format!("诊断已提交。报告编号 {receipt}")
                    }
                });
            }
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
                InvalidateRect(self.hwnd, null(), 0);
                let auto_copy = std::mem::take(&mut self.pending_copy_invite);
                let auto_qr = std::mem::take(&mut self.pending_show_qr);
                if auto_qr && self.access_state.link.is_some() {
                    self.open_qr_page_now();
                    return;
                }
                if auto_copy && self.access_state.link.is_some() {
                    let ok = self.copy_current_invite_link();
                    self.status(if ok {
                        "已开启并复制本机连接码，发给对方即可远程连接。"
                    } else {
                        "邀请已开启，但剪贴板暂不可用，请再点一次复制。"
                    });
                    return;
                }
                match response {
                    AccessReply::Quiet => {}
                    AccessReply::Refreshed => self.status("已刷新本机接收状态。"),
                    AccessReply::Enabled => self.status("邀请准备好后，可以复制链接或显示二维码。"),
                    AccessReply::Disabled => self.status("已关闭邀请。"),
                    AccessReply::Approved => self.status("已允许此次网络请求。"),
                }
            }
            Err(error) => {
                self.pending_copy_invite = false;
                self.pending_show_qr = false;
                self.status(&error);
            }
        }
        if IsWindow(self.hwnd) != 0 && self.routes.as_ref().is_some_and(|panel| panel.closing) {
            DestroyWindow(self.hwnd);
        }
        if self.authorized_requested && self.page == Page::Access && IsWindow(self.hwnd) != 0 {
            self.open_authorized_devices();
        }
        if IsWindow(self.hwnd) != 0 {
            if let Some((msg, next_work)) = self.pending_work.take() {
                self.started(&msg, next_work);
            }
        }
    }

    pub(super) unsafe fn show_result(&self, result: Result<(), String>, success: &str) {
        match result {
            Ok(()) => self.status(success),
            Err(error) => self.status(&error),
        }
    }

    pub(super) unsafe fn close(&mut self) {
        if self.upload_in_flight
            && !confirm(
                self.hwnd,
                "诊断摘要正在后台提交中。关闭窗口不会取消本次提交，重开诊断页可查看最近提交回执。确定关闭吗？",
                "正在提交诊断",
            )
        {
            return;
        }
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

}

impl Drop for Dialog {
    fn drop(&mut self) {
        if let Some(flag) = &self.cancellation {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

