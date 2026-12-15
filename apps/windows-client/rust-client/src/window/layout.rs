use super::*;

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub(super) dpi: i32,
    pub(super) width: i32,
    pub(super) height: i32,
    pub(super) rail: i32,
    pub(super) main: i32,
    pub(super) body: i32,
}

impl Layout {
    pub(super) unsafe fn read(hwnd: HWND, dpi: i32) -> Self {
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect);
        let width = rect.right * 96 / dpi;
        let height = rect.bottom * 96 / dpi;
        let rail = (width * 24 / 100).clamp(210, 266);
        let main = rail + 28;
        Self {
            dpi,
            width,
            height,
            rail,
            main,
            body: (width - main - 28).max(320),
        }
    }

    pub(super) fn home_left_bento(&self) -> Bounds {
        let w = (self.body * 41 / 100).clamp(220, 344);
        Bounds::new(self.main, 86, w, 198)
    }

    pub(super) fn home_right_bento(&self) -> Bounds {
        let left = self.home_left_bento();
        let rx = left.x + left.w + 14;
        Bounds::new(rx, 86, (self.main + self.body - rx).max(180), 198)
    }

    pub(super) fn connection_cancel(&self) -> Bounds {
        let r = self.home_right_bento();
        Bounds::new(r.x + r.w - 118, r.y + 132, 100, 36)
    }

    pub(super) fn connection_progress(&self) -> Bounds {
        let r = self.home_right_bento();
        let left = r.x + 20;
        Bounds::new(left, r.y + 148, self.connection_cancel().x - left - 14, 4)
    }

    pub(super) fn app_search_capsule(&self, apps_y: i32) -> Option<Bounds> {
        let toolbar_y = apps_y + 12;
        let compact = self.body < 568;
        let filter_x = self.main + if compact { 14 } else { 92 };
        let search_x = filter_x + 164;
        let cap_x = search_x + 36;
        let cap_w = (self.width - 276 - cap_x).min(200);
        (cap_w >= 48).then(|| Bounds::new(cap_x, toolbar_y, cap_w, 32))
    }

    pub(super) fn settings_left_studio(&self) -> Bounds {
        let left_w = (self.body - 14) / 2;
        Bounds::new(self.main, 86, left_w, 162)
    }

    pub(super) fn settings_right_studio(&self) -> Bounds {
        let left = self.settings_left_studio();
        let rx = left.x + left.w + 14;
        Bounds::new(rx, 86, self.main + self.body - rx, 162)
    }

    pub(super) fn settings_middle_studio(&self) -> Bounds {
        Bounds::new(self.main, 258, self.body, 96)
    }

    pub(super) fn settings_resolution_capsule(&self) -> Bounds {
        let l = self.settings_left_studio();
        Bounds::new(l.x + 76, l.y + 34, (l.w - 94).max(80), 32)
    }

    pub(super) fn settings_fps_capsule(&self) -> Bounds {
        let l = self.settings_left_studio();
        Bounds::new(l.x + 76, l.y + 108, 66, 32)
    }

    pub(super) fn settings_bitrate_capsule(&self) -> Bounds {
        let r = self.settings_right_studio();
        Bounds::new(r.x + 92, r.y + 116, (r.w - 110).max(80), 32)
    }

    pub(super) fn add_name_capsule(&self) -> Bounds {
        Bounds::new(self.main + 24, 168, self.body - 48, 36)
    }

    pub(super) fn add_address_capsule(&self) -> Bounds {
        Bounds::new(self.main + 24, 256, self.body - 48, 36)
    }
}

impl Controls {
    pub(super) unsafe fn layout(
        &self,
        frame: Layout,
        page: Page,
        editing: bool,
        _presets: bool,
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
        let show_in_capsule = |handle, visible: bool, cap: Bounds| {
            let ih = 20.min(cap.h.saturating_sub(6)).max(14);
            show(
                handle,
                visible,
                cap.x + 11,
                cap.y + (cap.h - ih) / 2,
                cap.w - 22,
                ih,
            );
        };

        let home = page == Page::Home;
        let connecting = home && connecting;
        let settings = page == Page::Settings;
        let add = page == Page::Add;

        set_text(
            self.title,
            if home {
                "连接"
            } else if settings {
                "画面与输入"
            } else if editing {
                "设备信息"
            } else {
                "添加设备"
            },
        );
        set_text(
            self.subtitle,
            if home {
                "允许其他设备连接这台电脑，或选择远端电脑进入桌面与传输文件"
            } else if settings {
                "点选分辨率档位、滑动编码分段或点亮功能磁贴，定制你的串流工作台"
            } else {
                "输入对方电脑地址，或直接粘贴对方发来的 PiuLink 连接码"
            },
        );

        // Left Navigation Rail: 连接 | 画面与输入 | 我的设备 | 查找局域网设备 | 应用设置
        show(self.home, true, 16, 78, rail - 32, 39);
        show(self.settings, true, 16, 121, rail - 32, 39);
        show(self.devices_label, true, 24, 186, rail - 98, 26);
        show(self.load, true, rail - 72, 186, 56, 26);
        show(
            self.devices,
            self.has_devices(),
            16,
            220,
            rail - 32,
            (height - 336).max(60),
        );
        show(self.discover, true, 16, height - 104, rail - 32, 37);
        show(self.compatibility, true, 16, height - 58, rail - 32, 38);

        // Top Page Header
        let show_history = home || (add && !editing);
        let show_add = home;
        let header_right_reserve = if home {
            280
        } else if settings || show_history {
            156
        } else {
            24
        };
        show(self.title, true, main, 20, (body - header_right_reserve).max(120), 36);
        show(self.subtitle, true, main, 56, (body - header_right_reserve).max(160), 22);
        show(
            self.connection_history,
            show_history,
            if home { width - 282 } else { width - 148 },
            26,
            112,
            38,
        );
        show(self.add, show_add, width - 162, 26, 134, 38);
        show(self.save_settings, settings, width - 154, 26, 126, 38);

        // Footer Status Bar
        let cancel_active =
            windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(self.cancel) != 0;
        show(
            self.status,
            !connecting,
            main + 4,
            height - 42,
            if cancel_active { body - 108 } else { body - 16 },
            24,
        );
        if connecting {
            let Bounds { x, y, w, h } = frame.connection_cancel();
            show(self.cancel, true, x, y, w, h);
        } else {
            show(self.cancel, cancel_active, width - 116, height - 46, 88, 34);
        }

        // ====================================================================
        // Page::Home — Asymmetric 2-Card Bento Pairing Deck + Remote Apps
        // ====================================================================
        let left_bento = frame.home_left_bento();
        let lb_inner = left_bento.w - 28;
        let copy_w = (lb_inner * 45 / 100).max(82);
        let qr_w = (lb_inner * 26 / 100).max(48);
        let host_w = (lb_inner - copy_w - qr_w - 12).max(48);
        let lb_btn_y = left_bento.y + left_bento.h - 50;
        show(
            self.copy_local_invite,
            home,
            left_bento.x + 14,
            lb_btn_y,
            copy_w,
            36,
        );
        show(
            self.show_local_qr,
            home,
            left_bento.x + 14 + copy_w + 6,
            lb_btn_y,
            qr_w,
            36,
        );
        show(
            self.host,
            home,
            left_bento.x + 14 + copy_w + 6 + qr_w + 6,
            lb_btn_y,
            host_w,
            36,
        );

        let right_bento = frame.home_right_bento();
        let art_reserve = if right_bento.w >= 360 { 104 } else { 24 };
        show(
            self.selected,
            home,
            right_bento.x + 20,
            right_bento.y + 38,
            (right_bento.w - 20 - art_reserve).max(120),
            34,
        );
        show(
            self.selected_detail,
            home && !connecting,
            right_bento.x + 20,
            right_bento.y + 74,
            (right_bento.w - 20 - art_reserve).max(120),
            20,
        );
        show(
            self.connection_heading,
            connecting,
            right_bento.x + 20,
            right_bento.y + 76,
            (right_bento.w - 40).max(120),
            22,
        );
        show(
            self.connection_status,
            connecting,
            right_bento.x + 20,
            right_bento.y + 100,
            (right_bento.w - 40).max(120),
            22,
        );

        let has_dev = self.has_devices();
        let rb_cta_y = right_bento.y + 104;
        let rb_avail = right_bento.w - 36;
        let stream_w = (rb_avail * 40 / 100).clamp(96, 134);
        let ft_w = (rb_avail * 31 / 100).clamp(76, 102);
        let ssh_w = (rb_avail - stream_w - ft_w - 16).clamp(64, 96);
        show(
            self.stream,
            home && !connecting,
            right_bento.x + 20,
            rb_cta_y,
            if has_dev { stream_w } else { 138 },
            38,
        );
        show(
            self.file_transfer,
            home && !connecting && has_dev,
            right_bento.x + 20 + stream_w + 8,
            rb_cta_y,
            ft_w,
            38,
        );
        show(
            self.device_ssh,
            home && !connecting && has_dev,
            right_bento.x + 20 + stream_w + 8 + ft_w + 8,
            rb_cta_y,
            ssh_w,
            38,
        );

        // Quick remote-device utility chips tucked neatly at bottom of Right Bento Card
        let chip_y = right_bento.y + 152;
        let wide_rb = right_bento.w >= 400;
        set_text(self.edit_device, if wide_rb { "设备信息" } else { "信息" });
        set_text(self.device_routes, if wide_rb { "连接线路" } else { "线路" });
        set_text(self.quit_remote, if wide_rb { "结束应用" } else { "结束" });
        let chips: &[(HWND, i32)] = if wide_rb {
            &[
                (self.wake, 54),
                (self.edit_device, 76),
                (self.device_routes, 76),
                (self.quit_remote, 78),
            ]
        } else {
            &[
                (self.wake, 44),
                (self.edit_device, 50),
                (self.device_routes, 50),
                (self.quit_remote, 54),
            ]
        };
        let mut chip_x = right_bento.x + 20;
        for &(handle, cw) in chips {
            show(handle, home && !connecting && has_dev, chip_x, chip_y, cw, 28);
            chip_x += cw + 6;
        }

        // Inline Recent Devices Strip
        show(
            self.recent_devices_label,
            home && recent_count != 0,
            main + 4,
            298,
            68,
            26,
        );
        let rec_area_x = main + 76;
        let rec_area_w = (body - 76).max(150);
        let recent_width = (rec_area_w - 2 * 8) / RECENT_DEVICE_COUNT as i32;
        for (i, button) in self.recent_devices.iter().copied().enumerate() {
            show(
                button,
                home && i < recent_count,
                rec_area_x + i as i32 * (recent_width + 8),
                295,
                recent_width,
                32,
            );
        }

        // Remote Applications Stage
        let apps_y = history::home_apps_y(recent_count != 0);
        let toolbar_y = apps_y + 12;
        let compact = body < 568;
        let filter_x = main + if compact { 14 } else { 92 };
        let search_x = filter_x + 164;
        let search_cap = frame.app_search_capsule(apps_y);
        let show_search = home && search_cap.is_some();
        show(
            self.apps_title,
            home && !compact,
            main + 18,
            toolbar_y,
            72,
            32,
        );
        show(self.apps_all, home, filter_x, toolbar_y, 48, 32);
        show(self.apps_recent, home, filter_x + 53, toolbar_y, 48, 32);
        show(self.apps_favorites, home, filter_x + 106, toolbar_y, 48, 32);
        show(
            self.app_search_label,
            show_search,
            search_x,
            toolbar_y + 4,
            34,
            24,
        );
        if let Some(cap) = search_cap {
            show_in_capsule(self.app_search, show_search, cap);
        } else {
            show(self.app_search, false, 0, 0, 1, 1);
        }
        show(self.app_favorite, home, width - 268, toolbar_y, 74, 32);
        show(self.load_apps, home, width - 188, toolbar_y, 68, 32);
        show(self.start_app, home, width - 114, toolbar_y, 68, 32);
        show(
            self.apps,
            home && SendMessageW(self.apps, LB_GETCOUNT, 0, 0) > 0,
            main + 14,
            apps_y + 52,
            body - 28,
            (height - apps_y - 114).max(40),
        );

        // ====================================================================
        // Page::Settings — Creative Bento Studio Layout
        // ====================================================================
        let left_s = frame.settings_left_studio();
        let right_s = frame.settings_right_studio();
        let mid_s = frame.settings_middle_studio();

        // Left Studio Card: Resolution & High-FPS Presets + Custom Capsules
        show(self.settings_label, settings, left_s.x + 18, left_s.y + 10, left_s.w - 36, 20);
        show(self.setting_labels[0], settings, left_s.x + 18, left_s.y + 39, 54, 22);
        let res_cap = frame.settings_resolution_capsule();
        show_in_capsule(self.resolution, settings, res_cap);

        let res_count = (self.resolution_presets.len() + 1) as i32;
        let res_preset_w = (res_cap.w - (res_count - 1) * 4) / res_count;
        for (i, &h) in self.resolution_presets.iter().enumerate() {
            show(
                h,
                settings,
                res_cap.x + i as i32 * (res_preset_w + 4),
                left_s.y + 72,
                res_preset_w,
                26,
            );
        }
        show(
            self.more_resolutions,
            settings,
            res_cap.x + self.resolution_presets.len() as i32 * (res_preset_w + 4),
            left_s.y + 72,
            res_preset_w,
            26,
        );

        show(self.setting_labels[1], settings, left_s.x + 18, left_s.y + 113, 54, 22);
        let fps_cap = frame.settings_fps_capsule();
        show_in_capsule(self.fps, settings, fps_cap);
        let fps_base_x = fps_cap.x + fps_cap.w + 8;
        let fps_avail_w = (left_s.x + left_s.w - 18 - fps_base_x).max(116);
        let fps_count = self.fps_presets.len() as i32;
        let fps_preset_w = (fps_avail_w - (fps_count - 1) * 3) / fps_count;
        for (i, &h) in self.fps_presets.iter().enumerate() {
            show(
                h,
                settings,
                fps_base_x + i as i32 * (fps_preset_w + 3),
                left_s.y + 111,
                fps_preset_w,
                26,
            );
        }

        // Right Studio Card: Segmented Codec + Segmented Bitrate Mode + Bitrate Capsule
        let seg_x = right_s.x + 92;
        let seg_w = (right_s.w - 110).max(120);
        show(self.setting_labels[5], settings, right_s.x + 18, right_s.y + 38, 70, 22);
        show(self.codec, settings, seg_x, right_s.y + 33, seg_w, 180);

        show(self.setting_labels[3], settings, right_s.x + 18, right_s.y + 79, 70, 22);
        show(self.rate, settings, seg_x, right_s.y + 74, seg_w, 180);

        show(self.setting_labels[2], settings, right_s.x + 18, right_s.y + 121, 72, 22);
        show_in_capsule(self.bitrate, settings, frame.settings_bitrate_capsule());

        // Middle Studio Card: Window Mode (Segmented) + Surround Audio (Segmented) + Display & Tools
        let half_m = (mid_s.w - 48) / 2;
        let m_left_x = mid_s.x + 18;
        let m_right_x = m_left_x + half_m + 12;
        show(self.setting_labels[4], settings, m_left_x, mid_s.y + 15, 68, 22);
        show(self.mode, settings, m_left_x + 74, mid_s.y + 10, (half_m - 78).max(110), 160);

        show(self.setting_labels[6], settings, m_right_x, mid_s.y + 15, 48, 22);
        show(self.audio, settings, m_right_x + 54, mid_s.y + 10, (half_m - 54).max(110), 160);

        show(self.setting_labels[7], settings, m_left_x, mid_s.y + 60, 56, 22);
        let disp_w = (half_m - 60 - 82).max(86);
        show(self.display, settings, m_left_x + 58, mid_s.y + 55, disp_w, 180);
        show(self.load_displays, settings, m_left_x + 58 + disp_w + 6, mid_s.y + 55, 74, 34);

        let adv_w = (half_m * 54 / 100).clamp(96, 132);
        let key_w = (half_m - adv_w - 8).clamp(76, 108);
        show(self.key_mappings, settings, m_right_x, mid_s.y + 55, key_w, 34);
        show(self.advanced_profile, settings, m_right_x + key_w + 8, mid_s.y + 55, adv_w, 34);

        // Bottom 3×2 Illuminated Control-Center Bento Feature Grid
        let bento_top = 366;
        let avail_bento_h = (height - 60 - bento_top).max(96);
        let tile_gap = 10;
        let tile_h = ((avail_bento_h - tile_gap) / 2).clamp(44, 62);
        let tile_w = (body - tile_gap * 2) / 3;
        let tiles = [
            self.hdr,
            self.vsync,
            self.privacy,
            self.play_audio_on_host,
            self.desktop_mouse,
            self.share_clipboard,
        ];
        for (idx, handle) in tiles.into_iter().enumerate() {
            let col = (idx % 3) as i32;
            let row = (idx / 3) as i32;
            show(
                handle,
                settings,
                main + col * (tile_w + tile_gap),
                bento_top + row * (tile_h + tile_gap),
                tile_w,
                tile_h,
            );
        }

        // ====================================================================
        // Page::Add — Device Pairing / Edit Card
        // ====================================================================
        show(self.name_label, add, main + 24, 138, body - 48, 24);
        show_in_capsule(self.add_name, add, frame.add_name_capsule());
        show(self.address_label, add, main + 24, 226, body - 48, 24);
        show_in_capsule(self.add_address, add, frame.add_address_capsule());
        show(self.save, add, main + 24, 320, 128, 38);
        show(self.import_qr, add && !editing, main + 162, 320, 152, 38);
        show(self.remove, add && editing, width - 156, 320, 102, 38);
    }

    pub(super) unsafe fn has_devices(&self) -> bool {
        SendMessageW(self.devices, LB_GETCOUNT, 0, 0) > 0
    }

    pub(super) unsafe fn redraw_presets(&self) {
        for &handle in self
            .resolution_presets
            .iter()
            .chain([&self.more_resolutions])
            .chain(&self.fps_presets)
        {
            InvalidateRect(handle, null(), 0);
        }
    }
}

pub(super) fn preset_index(id: u16) -> Option<(bool, usize)> {
    if let Some(index) = id
        .checked_sub(RESOLUTION_PRESET)
        .filter(|&offset| (offset as usize) < RESOLUTION_PRESETS.len())
    {
        return Some((true, index as usize));
    }
    if let Some(index) = id
        .checked_sub(FPS_PRESET)
        .filter(|&offset| offset < 4 && (offset as usize) < FPS_PRESETS.len())
    {
        return Some((false, index as usize));
    }
    if let Some(index) = id
        .checked_sub(FPS_PRESET_EXT)
        .map(|offset| 4 + offset as usize)
        .filter(|&index| index < FPS_PRESETS.len())
    {
        return Some((false, index));
    }
    None
}
