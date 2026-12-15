use super::*;

pub(super) fn safe_address(address: &str) -> &str {
    if address.contains("://") || address.contains("/i/") {
        "PiuLink 邀请"
    } else {
        address
            .strip_suffix(":48989")
            .or_else(|| address.strip_suffix(":47989"))
            .unwrap_or(address)
    }
}

pub(super) struct Controls {
    pub(super) title: HWND,
    pub(super) subtitle: HWND,
    pub(super) home: HWND,
    pub(super) settings: HWND,
    pub(super) add: HWND,
    pub(super) connection_history: HWND,
    pub(super) copy_local_invite: HWND,
    pub(super) show_local_qr: HWND,
    pub(super) host: HWND,
    pub(super) edit_device: HWND,
    pub(super) device_routes: HWND,
    pub(super) device_ssh: HWND,
    pub(super) start_app: HWND,
    pub(super) selected_detail: HWND,
    pub(super) apps_title: HWND,
    pub(super) recent_devices_label: HWND,
    pub(super) recent_devices: [HWND; RECENT_DEVICE_COUNT],
    pub(super) apps_all: HWND,
    pub(super) apps_recent: HWND,
    pub(super) apps_favorites: HWND,
    pub(super) app_search_label: HWND,
    pub(super) app_search: HWND,
    pub(super) app_favorite: HWND,
    pub(super) load: HWND,
    pub(super) discover: HWND,
    pub(super) compatibility: HWND,
    pub(super) key_mappings: HWND,
    pub(super) devices_label: HWND,
    pub(super) devices: HWND,
    pub(super) name_label: HWND,
    pub(super) add_name: HWND,
    pub(super) address_label: HWND,
    pub(super) add_address: HWND,
    pub(super) import_qr: HWND,
    pub(super) save: HWND,
    pub(super) remove: HWND,
    pub(super) selected: HWND,
    pub(super) load_apps: HWND,
    pub(super) load_displays: HWND,
    pub(super) wake: HWND,
    pub(super) quit_remote: HWND,
    pub(super) file_transfer: HWND,
    pub(super) apps: HWND,
    pub(super) settings_label: HWND,
    pub(super) save_settings: HWND,
    pub(super) advanced_profile: HWND,
    pub(super) resolution: HWND,
    pub(super) fps: HWND,
    pub(super) resolution_presets: [HWND; RESOLUTION_PRESETS.len()],
    pub(super) more_resolutions: HWND,
    pub(super) fps_presets: [HWND; FPS_PRESETS.len()],
    pub(super) bitrate: HWND,
    pub(super) rate: HWND,
    pub(super) mode: HWND,
    pub(super) codec: HWND,
    pub(super) audio: HWND,
    pub(super) display: HWND,
    pub(super) setting_labels: [HWND; 8],
    pub(super) hdr: HWND,
    pub(super) desktop_mouse: HWND,
    pub(super) play_audio_on_host: HWND,
    pub(super) vsync: HWND,
    pub(super) privacy: HWND,
    pub(super) share_clipboard: HWND,
    pub(super) stream: HWND,
    pub(super) status: HWND,
    pub(super) connection_heading: HWND,
    pub(super) connection_status: HWND,
    pub(super) cancel: HWND,
}

impl Controls {
    pub(super) unsafe fn new(parent: HWND) -> Self {
        let create = |class, style_flags, id, label| control(parent, class, style_flags, id, label);
        let label = |id, value| create("STATIC", SS_LEFTNOWORDWRAP, id, value);
        let text = |value| label(0, value);
        let button = |id, label| create("BUTTON", WS_TABSTOP | BS_OWNERDRAW as u32, id, label);
        let checkbox = |label| create("BUTTON", WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0, label);
        let edit = |id| create("EDIT", WS_TABSTOP | ES_AUTOHSCROLL as u32, id, "");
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
            title: label(TITLE, "连接"),
            subtitle: label(SUBTITLE, "允许其他设备连接这台电脑，或立即连接远端桌面"),
            home: button(HOME, "连接"),
            settings: button(SETTINGS, "画面与输入"),
            add: button(ADD, "＋ 添加设备"),
            connection_history: button(CONNECTION_HISTORY, "连接历史"),
            copy_local_invite: button(COPY_LOCAL_INVITE, "复制连接码"),
            show_local_qr: button(SHOW_LOCAL_QR, "二维码"),
            host: button(HOST, "被控管理"),
            edit_device: button(EDIT_DEVICE, "信息"),
            device_routes: button(DEVICE_ROUTES, "线路"),
            device_ssh: button(DEVICE_SSH, "SSH/SFTP"),
            start_app: button(SELECTED_APP, "连接应用"),
            selected_detail: label(
                SELECTED_DETAIL,
                "通过局域网发现电脑，或粘贴对方发来的连接码",
            ),
            apps_title: text("远程应用"),
            recent_devices_label: label(RECENT_DEVICES_LABEL, "最近连接"),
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
            compatibility: button(COMPATIBILITY, "应用设置"),
            key_mappings: button(KEY_MAPPINGS, "按键映射"),
            devices_label: label(DEVICES_LABEL, "我的设备"),
            devices: list(DEVICES),
            name_label: text("设备名称"),
            add_name: edit(0),
            address_label: text("电脑地址或 PiuLink 连接码"),
            add_address: edit(0),
            import_qr: button(IMPORT_QR, "识别二维码图片"),
            save: button(SAVE, "保存设备"),
            remove: button(REMOVE, "移除设备"),
            selected: label(SELECTED_DEVICE, "添加一台电脑"),
            load_apps: button(LOAD_APPS, "读取应用"),
            load_displays: button(LOAD_DISPLAYS, "刷新屏幕"),
            wake: button(WAKE, "唤醒"),
            quit_remote: button(QUIT_REMOTE, "结束应用"),
            file_transfer: button(FILE_TRANSFER, "文件传输"),
            apps: list(APPLICATIONS),
            settings_label: text("分辨率与高刷档位"),
            save_settings: button(SAVE_SETTINGS, "保存设置"),
            advanced_profile: button(ADVANCED_PROFILE, "高级参数"),
            resolution: edit(RESOLUTION_FIELD),
            fps: edit(FPS_FIELD),
            resolution_presets: std::array::from_fn(|index| {
                button(
                    RESOLUTION_PRESET + index as u16,
                    RESOLUTION_PRESETS[index].0,
                )
            }),
            more_resolutions: button(MORE_RESOLUTIONS, "规格库"),
            fps_presets: std::array::from_fn(|index| {
                let id = if index < 4 {
                    FPS_PRESET + index as u16
                } else {
                    FPS_PRESET_EXT + (index - 4) as u16
                };
                button(id, FPS_PRESETS[index])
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
            cancel: {
                let handle = button(CANCEL, "取消");
                set_enabled(handle, false);
                ShowWindow(handle, SW_HIDE);
                handle
            },
        }
    }

    pub(super) unsafe fn set_busy(&self, busy: bool) {
        for handle in [
            self.load,
            self.home,
            self.settings,
            self.add,
            self.connection_history,
            self.copy_local_invite,
            self.show_local_qr,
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
        ShowWindow(self.cancel, if busy { SW_SHOW } else { SW_HIDE });
    }

    pub(super) unsafe fn enable_profile_fields(&self, enabled: bool) {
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
        .chain([self.more_resolutions])
        .chain(self.fps_presets)
        {
            set_enabled(handle, enabled);
        }
    }

    pub(super) unsafe fn set_fonts(&self, fonts: &Fonts) {
        let groups: &[(HFONT, &[HWND])] = &[
            (fonts.title, &[self.title]),
            (fonts.hero, &[self.selected]),
            (fonts.section, &[self.settings_label, self.recent_devices_label]),
            (
                fonts.emphasis,
                &[
                    self.devices_label,
                    self.apps_title,
                    self.connection_heading,
                    self.hdr,
                    self.desktop_mouse,
                    self.play_audio_on_host,
                    self.vsync,
                    self.privacy,
                    self.share_clipboard,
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
            (58 * fonts.dpi / 96) as isize,
        );
        SendMessageW(
            self.apps,
            LB_SETITEMHEIGHT,
            0,
            (36 * fonts.dpi / 96) as isize,
        );
    }
}

pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub(super) unsafe fn control(parent: HWND, class: &str, style_flags: u32, id: u16, label: &str) -> HWND {
    let handle = CreateWindowExW(
        0,
        wide(class).as_ptr(),
        wide(label).as_ptr(),
        WS_CHILD | WS_VISIBLE | style_flags,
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
    style::controls::subclass_any_control(handle);
    handle
}

pub(super) unsafe fn get_text(handle: HWND) -> String {
    let mut text = vec![0; GetWindowTextLengthW(handle).clamp(0, 8192) as usize + 1];
    let size = GetWindowTextW(handle, text.as_mut_ptr(), text.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&text[..size])
}

pub(super) unsafe fn set_text(handle: HWND, label: &str) {
    SetWindowTextW(handle, wide(label).as_ptr());
}

pub(super) unsafe fn set_enabled(handle: HWND, enabled: bool) {
    windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow(handle, i32::from(enabled));
}

pub(super) unsafe fn append(handle: HWND, message: u32, text: &str) {
    SendMessageW(handle, message, 0, wide(text).as_ptr() as LPARAM);
}

pub(super) unsafe fn reset(handle: HWND, message: u32) {
    SendMessageW(handle, message, 0, 0);
}

pub(super) unsafe fn selected(handle: HWND, message: u32) -> Option<usize> {
    usize::try_from(SendMessageW(handle, message, 0, 0)).ok()
}

pub(super) unsafe fn choose(handle: HWND, index: usize) {
    SendMessageW(handle, CB_SETCURSEL, index, 0);
}

pub(super) unsafe fn check(handle: HWND, enabled: bool) {
    SendMessageW(handle, BM_SETCHECK, usize::from(enabled), 0);
}

pub(super) unsafe fn checked(handle: HWND) -> bool {
    SendMessageW(handle, BM_GETCHECK, 0, 0) == 1
}

pub(super) unsafe fn combo_value(handle: HWND, options: &[&str]) -> String {
    selected(handle, CB_GETCURSEL)
        .and_then(|index| options.get(index))
        .unwrap_or(&options[0])
        .to_string()
}

pub(super) fn choice(value: &str, options: &[&str]) -> usize {
    options.iter().position(|item| *item == value).unwrap_or(0)
}

pub(super) unsafe fn confirm(window: HWND, message: &str) -> bool {
    confirm_connection(window, "确认操作", message, "确定")
}
