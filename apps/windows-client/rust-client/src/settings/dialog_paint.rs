use super::chrome::*;
use super::dialog::Dialog;
use super::{authorized_devices, routes, ssh};
use crate::window_style::{self as style, Bounds};
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::*,
    UI::{
        Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, ODT_BUTTON},
        Input::KeyboardAndMouse::GetFocus,
    },
};

impl Dialog {
    pub(super) unsafe fn paint(&self) {
        let ch = self.chrome.borrow();
        let palette = &ch.palette;
        let dpi = self.fonts.dpi;
        let px = |v| v * dpi / 96;
        let colors = palette.colors;
        let focus_hwnd = GetFocus();

        style::paint_buffered(self.hwnd, |context, paint| {
            FillRect(context, &paint.rcPaint, palette.background_brush);
            let card = |x, y, w, h, radius| {
                style::rounded(
                    context,
                    Bounds::new(x, y, w, h).rect(dpi),
                    px(radius),
                    palette.card,
                    Some(palette.border),
                );
            };
            if self.has_sidebar() {
                FillRect(
                    context,
                    &Bounds::new(0, 0, RAIL_WIDTH, HEIGHT).rect(dpi),
                    palette.rail_brush,
                );
                style::stroke(
                    context,
                    (px(RAIL_WIDTH) - 1, 0),
                    (px(RAIL_WIDTH) - 1, px(HEIGHT)),
                    1,
                    colors.border,
                );
                // Sliding rail pill across the gap between sidebar tabs
                let pill_y = self.rail_pill_y.pos;
                let pill_rect = RECT {
                    left: px(14),
                    top: (pill_y * dpi as f32 / 96.0).round() as i32,
                    right: px(RAIL_WIDTH - 14),
                    bottom: ((pill_y + 36.0) * dpi as f32 / 96.0).round() as i32,
                };
                style::rounded(
                    context,
                    pill_rect,
                    px(36),
                    colors.selected,
                    Some(colors.border),
                );

                style::rounded(
                    context,
                    Bounds::new(18, 20, 30, 30).rect(dpi),
                    px(9),
                    colors.accent,
                    None,
                );
                style::monitor(
                    context,
                    Bounds::new(24, 27, 18, 12),
                    dpi,
                    colors.accent,
                    colors.on_accent,
                );
                style::label(
                    context,
                    Bounds::new(56, 20, RAIL_WIDTH - 68, 30).rect(dpi),
                    "PiuLink 设置",
                    self.fonts.emphasis,
                    colors.rail_text,
                    DT_LEFT,
                );
                match self.page {
                    Page::Appearance => {
                        card(220, 74, 504, 182, 16);
                        style::stroke(
                            context,
                            (px(240), px(155)),
                            (px(704), px(155)),
                            1,
                            style::hairline_color(colors),
                        );
                        card(220, 268, 504, 116, 16);
                    }
                    Page::Access => {
                        card(220, 74, 504, 194, 18);
                        let badge_fill = if self.access_state.ready {
                            if colors.dark {
                                style::rgb(38, 41, 49)
                            } else {
                                colors.selected
                            }
                        } else {
                            colors.rail_light
                        };
                        let badge_ink = if self.access_state.ready {
                            colors.online
                        } else {
                            colors.muted
                        };
                        style::rounded(
                            context,
                            Bounds::new(240, 92, 36, 36).rect(dpi),
                            px(11),
                            badge_fill,
                            Some(if self.access_state.ready && colors.dark {
                                style::rgb(74, 80, 96)
                            } else {
                                colors.border
                            }),
                        );
                        style::dot(context, px(258), px(110), px(5).max(3), badge_ink);
                    }
                    Page::AuthorizedDevices => {
                        card(220, 74, 504, 420, 16);
                    }
                    Page::Update => {
                        card(220, 74, 504, 178, 16);
                        card(220, 268, 504, 134, 16);
                    }
                    Page::Diagnostics => {
                        card(220, 74, 504, 276, 16);
                        card(220, 364, 504, 130, 16);
                    }
                    Page::Guide => {
                        card(220, 74, 504, 226, 16);
                        card(220, 316, 504, 108, 16);
                    }
                    _ => {}
                }
            } else if self.page == Page::InviteCode {
                card(186, 62, 380, 452, 22);
                style::rounded(
                    context,
                    Bounds::new(221, 131, 310, 310).rect(dpi),
                    px(16),
                    style::WHITE,
                    Some(colors.border),
                );
                if let Some(code) = &self.invite_code {
                    draw_invite_code(context, dpi, code);
                }
            } else {
                card(28, 102, WIDTH - 56, 400, 16);
            }

            // Frosted capsules & recessed containers for visible EDIT / LISTBOX controls
            for ctrl in &self.controls {
                let Some((cap, is_edit)) = ctrl.capsule else {
                    continue;
                };
                if ctrl.page.is_some() && ctrl.page != Some(self.page) {
                    continue;
                }
                style::input_capsule(
                    context,
                    cap.rect(dpi),
                    dpi,
                    colors,
                    is_edit && focus_hwnd == ctrl.hwnd,
                );
            }
        });
    }

    pub(super) unsafe fn draw_button(&self, item: &DRAWITEMSTRUCT) -> bool {
        if item.CtlType != ODT_BUTTON {
            return false;
        }
        let ch = self.chrome.borrow();
        let palette = &ch.palette;
        let id = item.CtlID as u16;
        let dpi = self.fonts.dpi;
        let px = |v| v * dpi / 96;
        let colors = palette.colors;
        let sidebar = self.has_sidebar();
        let is_tab = matches!(
            id,
            APPEARANCE_TAB | ACCESS_TAB | UPDATE_TAB | DIAGNOSTIC_TAB | GUIDE_TAB
        );
        let active_tab = (id == APPEARANCE_TAB && self.page == Page::Appearance)
            || (id == ACCESS_TAB && matches!(self.page, Page::Access | Page::AuthorizedDevices))
            || (id == UPDATE_TAB && self.page == Page::Update)
            || (id == DIAGNOSTIC_TAB && self.page == Page::Diagnostics)
            || (id == GUIDE_TAB && self.page == Page::Guide);
        let in_rail = is_tab || (id == CLOSE && sidebar);
        let on_canvas = !in_rail
            && matches!(
                id,
                CLOSE
                    | ACCESS_REFRESH
                    | authorized_devices::OPEN
                    | authorized_devices::BACK
                    | authorized_devices::REFRESH
                    | ACCESS_BACK
                    | routes::REFRESH
                    | ssh::DISCONNECT
                    | ssh::FILES_DISCONNECT
            );
        let (hover, press) = style::controls::button_motion(item.hwndItem);
        let pressed = (item.itemState & ODS_SELECTED != 0) || press > 0.4;
        let disabled = item.itemState & ODS_DISABLED != 0;
        let primary = matches!(
            id,
            APPLY_APPEARANCE
                | UPDATE
                | UPLOAD
                | ACCESS_INVITE
                | ACCESS_QR_COPY
                | ACCESS_APPROVE
                | authorized_devices::TRUST
                | routes::ADD
                | routes::ACTIVATE
                | ssh::SAVE
                | ssh::CONNECT_TERMINAL
        );
        let destructive = matches!(
            id,
            ACCESS_STOP
                | UNINSTALL_PACKAGE
                | CLEAR_LOG
                | authorized_devices::REMOVE
                | routes::REMOVE
                | ssh::DISCONNECT
                | ssh::FILES_DISCONNECT
                | ssh::CANCEL_SETUP
                | ssh::RESET_HOST_KEY
        );
        let label = get_text(item.hwndItem);
        let bg_brush = if in_rail {
            palette.rail_brush
        } else if on_canvas {
            palette.background_brush
        } else {
            palette.card_brush
        };

        if is_tab {
            let tab_idx = match id {
                APPEARANCE_TAB => 0,
                ACCESS_TAB => 1,
                UPDATE_TAB => 2,
                DIAGNOSTIC_TAB => 3,
                _ => 4,
            };
            let btn_top_logical = (72 + tab_idx * 43) as f32;
            let pill_offset = ((self.rail_pill_y.pos - btn_top_logical) * dpi as f32 / 96.0).round() as i32;
            let overlap = (1.0 - (self.rail_pill_y.pos - btn_top_logical).abs() / 36.0).clamp(0.0, 1.0);
            let ink = style::lerp_color(
                if hover > 0.1 { colors.rail_text } else { colors.rail_muted },
                colors.on_selected,
                overlap,
            );
            let font = if active_tab {
                self.fonts.emphasis
            } else {
                self.fonts.body
            };
            style::draw_item_buffered(item, |dc, rc| {
                FillRect(dc, &rc, palette.rail_brush);
                if hover > 0.02 && overlap < 0.2 {
                    let h_fill = style::lerp_color(colors.rail, colors.rail_light, hover * 0.65);
                    style::rounded(dc, rc, rc.bottom - rc.top, h_fill, None);
                }
                let local_pill = RECT {
                    left: rc.left,
                    top: rc.top + pill_offset,
                    right: rc.right,
                    bottom: rc.bottom + pill_offset,
                };
                if local_pill.bottom > rc.top && local_pill.top < rc.bottom {
                    style::rounded(
                        dc,
                        local_pill,
                        rc.bottom - rc.top,
                        colors.selected,
                        Some(colors.border),
                    );
                }
                let mut text_rc = rc;
                text_rc.left += px(15);
                style::label(dc, text_rc, &label, font, ink, DT_LEFT);
            });
            return true;
        }

        let (base_fill, ink, border) = if id == CLOSE && sidebar {
            (colors.rail_light, colors.rail_text, Some(colors.border))
        } else if disabled {
            (colors.rail_light, colors.muted, Some(colors.border))
        } else if pressed {
            (colors.selected, colors.on_selected, Some(colors.border))
        } else if primary {
            (colors.accent, colors.on_accent, None)
        } else if destructive {
            (colors.danger_pill, colors.danger, Some(colors.border))
        } else if on_canvas {
            (colors.card, colors.ink, Some(colors.border))
        } else {
            (colors.rail_light, colors.ink, Some(colors.border))
        };
        let fill = if !disabled && !pressed && hover > 0.01 {
            style::brighten(
                base_fill,
                if primary { -10 } else { 8 } * (hover * 100.0) as i32 / 100,
            )
        } else {
            base_fill
        };
        let press_amt = if item.itemState & ODS_SELECTED != 0 {
            press.max(1.0)
        } else {
            press
        };
        let font = if primary {
            self.fonts.emphasis
        } else {
            self.fonts.body
        };

        style::draw_item_buffered(item, |dc, rc| {
            FillRect(dc, &rc, bg_brush);
            let squished = style::controls::squish_rect(rc, press_amt, dpi);
            let radius = (squished.bottom - squished.top).max(2);
            style::rounded(dc, squished, radius, fill, border);
            style::label(dc, squished, &label, font, ink, DT_CENTER);
            if item.itemState & ODS_FOCUS != 0 && item.itemState & ODS_NOFOCUSRECT == 0 {
                let mut focus = squished;
                InflateRect(&mut focus, -4, -4);
                DrawFocusRect(dc, &focus);
            }
        });
        true
    }
}

pub(super) unsafe fn draw_invite_code(context: HDC, dpi: i32, code: &qrcode::QrCode) {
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

#[cfg(test)]
mod tests {
    use super::super::dialog_window::window_proc;
    use super::super::system::wide;
    use super::super::host_config::*;
    use super::*;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use std::cell::RefCell;
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use std::sync::{atomic::AtomicBool, Arc};
    use windows_sys::Win32::Foundation::{LPARAM, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    #[test]
    pub(super) fn renders_every_qr_module_and_four_module_border_at_windows_dpi_scales() {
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

    #[test]
    pub(super) fn ctlcolorstatic_never_falls_back_to_white_while_dialog_is_mutably_borrowed() {
        unsafe {
            let class_name = wide("PiuLinkCtlColorBorrowTest");
            let instance = GetModuleHandleW(null());
            let _ = RegisterClassW(&WNDCLASSW {
                hInstance: instance,
                lpszClassName: class_name.as_ptr(),
                lpfnWndProc: Some(window_proc),
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                wide("Borrow test").as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                752,
                580,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            assert!(!hwnd.is_null());

            let dialog = Dialog::new(
                hwnd,
                null_mut(),
                Path::new("BorrowFixture.exe"),
                96,
                Page::Access,
                Context::Settings,
            );
            let chrome = dialog.chrome.clone();
            if let Ok(mut ch) = chrome.try_borrow_mut() {
                ch.palette = Palette::new(true);
            }
            let state = Box::new(WindowState {
                dialog: RefCell::new(dialog),
                chrome,
            });
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                (&*state as *const WindowState) as isize,
            );

            // Hold a mutable borrow of `dialog` (simulating `done()` / `command()`)
            let mut active_borrow = state.dialog.borrow_mut();
            let info_label = GetDlgItem(hwnd, ACCESS_INFO as i32);
            assert!(!info_label.is_null());

            let dc = CreateCompatibleDC(null_mut());
            let brush = SendMessageW(
                hwnd,
                WM_CTLCOLORSTATIC,
                dc as WPARAM,
                info_label as LPARAM,
            ) as HBRUSH;
            assert!(!brush.is_null());
            let mut lb = LOGBRUSH::default();
            assert!(
                GetObjectW(
                    brush as _,
                    std::mem::size_of::<LOGBRUSH>() as i32,
                    (&mut lb as *mut LOGBRUSH).cast(),
                ) > 0
            );
            assert_eq!(lb.lbColor, style::Colors::palette(true).card);
            assert_ne!(lb.lbColor, 0x00ff_ffff);

            active_borrow.cancellation = Some(Arc::new(AtomicBool::new(false)));
            assert!(active_borrow.send.send(Ok(Work::Logs("fixture".into()))).is_ok());
            SendMessageW(hwnd, WORKER_COMPLETE, 0, 0);
            assert!(active_borrow.cancellation.is_some());
            drop(active_borrow);
            SendMessageW(hwnd, WM_COMMAND, 0, info_label as LPARAM);
            let mut posted = MSG::default();
            assert_ne!(PeekMessageW(&mut posted, hwnd, WORKER_COMPLETE, WORKER_COMPLETE, PM_REMOVE), 0);
            DispatchMessageW(&posted);
            assert!(state.dialog.borrow().cancellation.is_none());
            DeleteDC(dc);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DestroyWindow(hwnd);
        }
    }

    #[test]
    pub(super) fn host_engine_config_round_trip_preserves_unknown_keys_and_multiline_blocks() {
        let existing = "\
# PiuLink RustHost configuration
port = 48100
audio_exclude_processes = QQ.exe, Discord.exe
dd_mode_remapping = {
  \"mixed\": [{\"note\": \"keep encoder = fake inside json\"}]
}
capture = ddx
encoder = nvenc
hevc_mode = 2
nvenc_preset = 4
stream_audio = disabled
upnp = 1
fec_percentage = 35
ping_timeout = 15000
";
        let parsed = parse_host_engine_config(existing);
        assert_eq!(parsed.capture, "ddx");
        assert_eq!(parsed.encoder, "nvenc");
        assert_eq!(parsed.hevc_mode, "2");
        assert_eq!(parsed.av1_mode, "");
        assert_eq!(parsed.nvenc_preset, "4");
        assert!(!parsed.stream_audio);
        assert!(parsed.upnp);
        assert_eq!(parsed.fec_percentage, 35);
        assert_eq!(parsed.ping_timeout, 15000);

        let mut updated = parsed.clone();
        updated.capture = "wgc".to_owned();
        updated.encoder = "quicksync".to_owned();
        updated.adapter_name = "NVIDIA GeForce RTX 5090 D".to_owned();
        updated.output_name = "{03359fa9-133a-53b3-9115-3abcc2342abd}".to_owned();
        updated.av1_mode = "3".to_owned();
        updated.nvenc_preset.clear(); // auto -> should be omitted
        updated.nvenc_twopass = "quarter_res".to_owned();
        updated.nvenc_split_encode = "driver_decides".to_owned();
        updated.nvenc_realtime_hags = true;
        updated.amd_quality = "quality".to_owned();
        updated.amd_usage = "ultralowlatency".to_owned();
        updated.amd_rc = "vbr_latency".to_owned();
        updated.qsv_preset = "faster".to_owned();
        updated.sw_preset = "veryfast".to_owned();
        updated.stream_audio = true;
        updated.upnp = false;
        updated.fec_percentage = 255;
        updated.ping_timeout = -1;

        let dir = std::env::temp_dir().join(format!(
            "piulink-engine-conf-test-{}",
            uuid::Uuid::new_v4()
        ));
        let conf_path = dir.join("host.conf");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&conf_path, existing).unwrap();

        save_host_engine_config_to(&conf_path, &updated).unwrap();
        let saved_text = std::fs::read_to_string(&conf_path).unwrap();

        // Unknown keys, comments, and multiline blocks must never be clobbered.
        assert!(saved_text.contains("# PiuLink RustHost configuration"));
        assert!(saved_text.contains("port = 48100"));
        assert!(saved_text.contains("audio_exclude_processes = QQ.exe, Discord.exe"));
        assert!(saved_text.contains("\"note\": \"keep encoder = fake inside json\""));
        assert!(!saved_text.contains("nvenc_preset ="));

        let reloaded = load_host_engine_config_from(&conf_path);
        assert_eq!(reloaded, updated);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    pub(super) fn host_engine_config_defaults_and_clamping_match_engine_contract() {
        let def = parse_host_engine_config("");
        assert_eq!(def, HostEngineConfig::default());
        assert!(def.stream_audio);
        assert!(!def.upnp);
        assert_eq!(def.fec_percentage, 20);
        assert_eq!(def.ping_timeout, -1);

        let invalid = parse_host_engine_config(
            "fec_percentage = 0\nping_timeout = -5\nhevc_mode = 9\nnvenc_preset = 99\n",
        );
        assert_eq!(invalid.fec_percentage, 20);
        assert_eq!(invalid.ping_timeout, -1);
        assert_eq!(invalid.hevc_mode, "");
        assert_eq!(invalid.nvenc_preset, "");

        let mut extreme = HostEngineConfig::default();
        extreme.fec_percentage = 999;
        extreme.ping_timeout = -99;
        let merged = merge_host_engine_config("port = 47989\n", &extreme);
        assert!(merged.contains("port = 47989"));
        assert!(merged.contains("fec_percentage = 255"));
        assert!(merged.contains("ping_timeout = -1"));
    }
}
