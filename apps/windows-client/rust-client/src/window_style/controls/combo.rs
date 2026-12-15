use super::{
    control_font, ctrl_prop_name, install_wnd_hook, query_parent_surface, silent_call_orig,
    start_leave_tracking, uninstall_wnd_hook, WndHook, ANIM_TIMER_ID, WM_MOUSELEAVE,
};
use crate::{
    settings::Appearance,
    window_style::{
        aa_line, animations_enabled, chevron_down, dot, lerp_color, paint_buffered, popovers, rgb,
        rounded, stroke, Colors, FrameClock, Spring,
    },
};
use std::{
    cell::RefCell,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::*,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            GetFocus, IsWindowEnabled, SetFocus, VK_DOWN, VK_F4, VK_LEFT, VK_RETURN, VK_RIGHT,
            VK_SPACE, VK_UP,
        },
        WindowsAndMessaging::*,
    },
};

// ============================================================================
// 5. Inline Sliding Segmented Capsule Track (2..=4 items) + Popover (>4 items)
// ============================================================================

struct ComboAnim {
    hover: Spring,
    seg_pos: Spring,
    hovered_seg: Option<usize>,
    open: bool,
    tracking: bool,
    clock: FrameClock,
}

unsafe fn combo_selected_text(hwnd: HWND) -> String {
    let cur = SendMessageW(hwnd, CB_GETCURSEL, 0, 0);
    if cur < 0 {
        return String::new();
    }
    combo_item_text(hwnd, cur as usize)
}

unsafe fn combo_item_text(hwnd: HWND, index: usize) -> String {
    let len = SendMessageW(hwnd, CB_GETLBTEXTLEN, index, 0);
    if len < 0 {
        return String::new();
    }
    // CB_GETLBTEXT has no destination-size argument and always copies the entire item.
    if len > 2048 {
        return "…".into();
    }
    let mut text = vec![0u16; len as usize + 1];
    let copied = SendMessageW(hwnd, CB_GETLBTEXT, index, text.as_mut_ptr() as LPARAM);
    String::from_utf16_lossy(&text[..(copied.max(0) as usize).min(text.len())])
}

pub unsafe fn combo_items(hwnd: HWND) -> (Vec<String>, Option<usize>) {
    let count = SendMessageW(hwnd, CB_GETCOUNT, 0, 0).clamp(0, 256) as usize;
    let cur = usize::try_from(SendMessageW(hwnd, CB_GETCURSEL, 0, 0)).ok();
    let mut list = Vec::with_capacity(count);
    for idx in 0..count {
        list.push(combo_item_text(hwnd, idx));
    }
    (list, cur)
}

fn compact_segment_label(raw: &str) -> &str {
    match raw {
        "自动 · 均衡" => "均衡",
        "自动 · 稳定" => "稳定",
        "自动 · 画质" => "画质",
        "无边框全屏" => "无边框",
        "5.1 声道" => "5.1",
        "7.1 声道" => "7.1",
        "跟随 Windows" => "跟随系统",
        "日间 · 冰霜" => "浅色",
        "夜间 · 冰晶" => "深空灰",
        "视频常用范围" => "有限",
        "完整范围" => "全范围",
        "全屏时发送到远端" => "全屏远端",
        "总是发送到远端" => "总是远端",
        other => other,
    }
}

fn uses_segmented_track(items: &[String], logical_w: i32) -> bool {
    if !(2..=4).contains(&items.len()) {
        return false;
    }
    let per_seg = logical_w / (items.len() as i32);
    if per_seg < 38 {
        return false;
    }
    items.iter().all(|item| {
        let label = compact_segment_label(item);
        label.chars().count() <= 6
    })
}

pub unsafe fn subclass_combo(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    let dpi = GetDpiForWindow(hwnd).max(96) as i32;
    let target_h = 34 * dpi / 96;
    SendMessageW(
        hwnd,
        CB_SETITEMHEIGHT,
        (-1isize) as usize,
        (28 * dpi / 96) as isize,
    );
    let cur = SendMessageW(hwnd, CB_GETCURSEL, 0, 0).max(0) as f32;
    let _ = install_wnd_hook(
        hwnd,
        Some(combo_proc),
        RefCell::new(ComboAnim {
            hover: Spring::new(0.0),
            seg_pos: Spring::new(cur),
            hovered_seg: None,
            open: false,
            tracking: false,
            clock: FrameClock::new(),
        }),
    );
    let mut wr = RECT::default();
    if GetWindowRect(hwnd, &mut wr) != 0 {
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            (wr.right - wr.left).max(1),
            target_h,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
    }
}

unsafe fn paint_segmented_combo(
    hwnd: HWND,
    dc: HDC,
    rect: RECT,
    items: &[String],
    colors: Colors,
    dpi: i32,
    anim: &ComboAnim,
) {
    let px = |v: i32| v * dpi / 96;
    let enabled = IsWindowEnabled(hwnd) != 0;
    let focused = GetFocus() == hwnd;
    let h = (rect.bottom - rect.top).max(2);
    let w = (rect.right - rect.left).max(2);
    let n = items.len();

    let track_fill = if colors.high_contrast {
        colors.canvas
    } else if colors.dark {
        rgb(21, 22, 25) // #151619 recessed track
    } else {
        rgb(230, 232, 238)
    };
    let track_rim = if focused {
        colors.accent
    } else if colors.dark && !colors.high_contrast {
        rgb(45, 47, 54) // #2D2F36
    } else {
        colors.border
    };
    rounded(dc, rect, h, track_fill, Some(track_rim));

    let pad = px(3).max(2);
    let inner_w = (w - pad * 2).max(n as i32);
    let seg_w = inner_w as f32 / (n as f32);

    // Subtle hover highlight on non-active segment
    if enabled {
        if let Some(h_idx) = anim.hovered_seg.filter(|&i| i < n) {
            let dist = (anim.seg_pos.pos - h_idx as f32).abs();
            if dist > 0.35 {
                let hx = rect.left as f32 + pad as f32 + h_idx as f32 * seg_w;
                let h_rect = RECT {
                    left: hx.round() as i32,
                    top: rect.top + pad,
                    right: (hx + seg_w).round() as i32,
                    bottom: rect.bottom - pad,
                };
                let hover_fill = if colors.dark {
                    rgb(33, 35, 41)
                } else {
                    rgb(238, 240, 245)
                };
                rounded(dc, h_rect, h - pad * 2, hover_fill, None);
            }
        }
    }

    // Subtle hairline dividers between inactive segments
    let div_col = if colors.dark {
        rgb(38, 40, 46)
    } else {
        rgb(214, 217, 225)
    };
    for i in 1..n {
        if (anim.seg_pos.pos - (i as f32 - 0.5)).abs() > 0.65 {
            let x = (rect.left as f32 + pad as f32 + i as f32 * seg_w).round() as i32;
            stroke(dc, (x, rect.top + px(8)), (x, rect.bottom - px(8)), 1, div_col);
        }
    }

    // 120Hz Sliding Pearl White Active Pill
    let clamped_pos = anim.seg_pos.pos.clamp(0.0, (n - 1) as f32);
    let pill_x = rect.left as f32 + pad as f32 + clamped_pos * seg_w;
    let pill_rect = RECT {
        left: pill_x.round() as i32,
        top: rect.top + pad,
        right: (pill_x + seg_w).round() as i32,
        bottom: rect.bottom - pad,
    };
    let pill_fill = if !enabled {
        colors.selected
    } else {
        colors.accent // Pearl White #F2F2F5 in dark, #18191C in light
    };
    rounded(dc, pill_rect, (h - pad * 2).max(2), pill_fill, None);

    // Draw segment labels with smooth color interpolation
    let base_font = control_font(hwnd);
    let bold_face = crate::window::wide("Microsoft YaHei UI");
    let bold_font = CreateFontW(
        -(13 * dpi / 96).max(10),
        0,
        0,
        0,
        FW_SEMIBOLD as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32,
        DEFAULT_PITCH as u32,
        bold_face.as_ptr(),
    );
    let old_mode = SetBkMode(dc, TRANSPARENT as i32);
    let old_font = SelectObject(dc, base_font);
    let old_col = GetTextColor(dc);

    for (i, raw) in items.iter().enumerate() {
        let active_weight = (1.0 - (clamped_pos - i as f32).abs()).clamp(0.0, 1.0);
        let inactive_ink = if enabled {
            colors.muted
        } else {
            lerp_color(colors.muted, track_fill, 0.4)
        };
        let active_ink = if enabled {
            colors.on_accent
        } else {
            colors.muted
        };
        let seg_ink = lerp_color(inactive_ink, active_ink, active_weight);
        SetTextColor(dc, seg_ink);
        if active_weight > 0.55 && !bold_font.is_null() {
            SelectObject(dc, bold_font);
        } else {
            SelectObject(dc, base_font);
        }
        let sx = rect.left as f32 + pad as f32 + i as f32 * seg_w;
        let mut s_rect = RECT {
            left: sx.round() as i32 + px(2),
            top: rect.top,
            right: (sx + seg_w).round() as i32 - px(2),
            bottom: rect.bottom,
        };
        let label = compact_segment_label(raw);
        let wide_label: Vec<u16> = label.encode_utf16().chain([0]).collect();
        DrawTextW(
            dc,
            wide_label.as_ptr(),
            -1,
            &mut s_rect,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
    }

    SelectObject(dc, old_font);
    SetTextColor(dc, old_col);
    SetBkMode(dc, old_mode);
    if !bold_font.is_null() {
        DeleteObject(bold_font);
    }
}

unsafe fn paint_combo_dc(hwnd: HWND, dc: HDC, anim: &ComboAnim) {
    let mut rect = RECT::default();
    GetClientRect(hwnd, &mut rect);
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w <= 0 || h <= 0 {
        return;
    }
    let dark = Appearance::load().dark();
    let colors = Colors::load(dark);
    let dpi = GetDpiForWindow(hwnd).max(96) as i32;
    let px = |v: i32| v * dpi / 96;
    let (brush, bg_col) = query_parent_surface(hwnd, dc, WM_CTLCOLORSTATIC, colors.card);
    if !brush.is_null() {
        FillRect(dc, &rect, brush);
    } else {
        let b = CreateSolidBrush(bg_col);
        FillRect(dc, &rect, b);
        DeleteObject(b);
    }

    let (items, _) = combo_items(hwnd);
    if uses_segmented_track(&items, w * 96 / dpi) {
        paint_segmented_combo(hwnd, dc, rect, &items, colors, dpi, anim);
        return;
    }

    let enabled = IsWindowEnabled(hwnd) != 0;
    let focused = GetFocus() == hwnd || anim.open;
    let hov = anim.hover.pos.clamp(0.0, 1.0);

    let base_fill = if !enabled {
        lerp_color(colors.rail_light, bg_col, 0.45)
    } else if anim.open {
        colors.selected
    } else {
        let hover_fill = if colors.dark {
            rgb(52, 55, 64)
        } else {
            rgb(228, 231, 238)
        };
        lerp_color(colors.rail_light, hover_fill, hov)
    };
    let rim = if !enabled {
        colors.border
    } else if focused {
        colors.accent
    } else if colors.dark && !colors.high_contrast {
        rgb(61, 64, 72)
    } else {
        colors.border
    };

    rounded(dc, rect, h.min(px(17)).max(6), base_fill, Some(rim));

    let ink = if enabled { colors.ink } else { colors.muted };
    if items.len() > 1 {
        let chevron_col = if enabled {
            if focused || hov > 0.3 {
                colors.ink
            } else {
                colors.muted
            }
        } else {
            colors.muted
        };
        let chev_cx = (rect.right - px(15)) as f32;
        let chev_cy = (rect.top + rect.bottom) as f32 * 0.5;
        let chev_sz = (4.2 * dpi as f32 / 96.0).max(3.0);
        let chev_th = (1.6 * dpi as f32 / 96.0).max(1.2);
        if anim.open {
            aa_line(
                dc,
                (chev_cx - chev_sz, chev_cy + chev_sz * 0.45),
                (chev_cx, chev_cy - chev_sz * 0.55),
                chev_th,
                chevron_col,
            );
            aa_line(
                dc,
                (chev_cx, chev_cy - chev_sz * 0.55),
                (chev_cx + chev_sz, chev_cy + chev_sz * 0.45),
                chev_th,
                chevron_col,
            );
        } else {
            chevron_down(dc, chev_cx, chev_cy, chev_sz, chev_th, chevron_col);
        }
    } else {
        // Single-item pill (e.g. "自动选择"): subtle emerald indicator dot instead of a dropdown arrow!
        dot(
            dc,
            rect.right - px(14),
            (rect.top + rect.bottom) / 2,
            px(3).max(2),
            if enabled { colors.online } else { colors.muted },
        );
    }

    let text = combo_selected_text(hwnd);
    if !text.is_empty() && rect.right - rect.left > px(36) {
        let mut text_rect = RECT {
            left: rect.left + px(13),
            top: rect.top,
            right: rect.right - px(26),
            bottom: rect.bottom,
        };
        let old_font = SelectObject(dc, control_font(hwnd));
        let old_mode = SetBkMode(dc, TRANSPARENT as i32);
        let old_col = SetTextColor(dc, ink);
        let wide_text: Vec<u16> = text.encode_utf16().chain([0]).collect();
        DrawTextW(
            dc,
            wide_text.as_ptr(),
            -1,
            &mut text_rect,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        SetTextColor(dc, old_col);
        SetBkMode(dc, old_mode);
        SelectObject(dc, old_font);
    }
}

unsafe fn notify_combo_selchange(hwnd: HWND, idx: usize) {
    SendMessageW(hwnd, CB_SETCURSEL, idx, 0);
    InvalidateRect(hwnd, null(), 0);
    let parent = GetParent(hwnd);
    if !parent.is_null() {
        let id = GetDlgCtrlID(hwnd) as u16 as usize;
        SendMessageW(
            parent,
            WM_COMMAND,
            id | ((CBN_SELCHANGE as usize) << 16),
            hwnd as LPARAM,
        );
    }
}

unsafe fn activate_combo_popover(hwnd: HWND, cell: *const RefCell<ComboAnim>) {
    if IsWindowEnabled(hwnd) == 0 {
        return;
    }
    let (items, active) = combo_items(hwnd);
    if items.len() <= 1 {
        return;
    }
    SetFocus(hwnd);
    if let Ok(mut anim) = (*cell).try_borrow_mut() {
        if anim.open {
            return;
        }
        anim.open = true;
    }
    InvalidateRect(hwnd, null(), 0);
    UpdateWindow(hwnd);

    let mut anchor = RECT::default();
    GetWindowRect(hwnd, &mut anchor);
    let chosen = popovers::open_popover_menu(
        hwnd,
        anchor,
        &items,
        active,
        Appearance::load().dark(),
    );

    if IsWindow(hwnd) == 0 {
        return;
    }
    if let Ok(mut anim) = (*cell).try_borrow_mut() {
        anim.open = false;
        anim.hover.snap(0.0);
        anim.tracking = false;
    }
    InvalidateRect(hwnd, null(), 0);

    if let Some(idx) = chosen {
        if Some(idx) != active {
            notify_combo_selchange(hwnd, idx);
        }
    }
}

unsafe fn step_combo_selection(hwnd: HWND, delta: isize) {
    let count = SendMessageW(hwnd, CB_GETCOUNT, 0, 0);
    if count <= 0 {
        return;
    }
    let cur = SendMessageW(hwnd, CB_GETCURSEL, 0, 0).max(0);
    let next = (cur + delta).clamp(0, count - 1);
    if next != cur {
        notify_combo_selchange(hwnd, next as usize);
    }
}

unsafe extern "system" fn combo_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let hook = GetPropW(hwnd, ctrl_prop_name().as_ptr()) as *const WndHook<RefCell<ComboAnim>>;
    if hook.is_null() {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let orig = (*hook).orig;
    let cell = &(*hook).data as *const RefCell<ComboAnim>;
    match message {
        WM_ERASEBKGND => return 1,
        WM_NCPAINT => return 0,
        WM_WINDOWPOSCHANGING => {
            let wp = lparam as *mut WINDOWPOS;
            if !wp.is_null() && ((*wp).flags & SWP_NOSIZE == 0) {
                let dpi = GetDpiForWindow(hwnd).max(96) as i32;
                (*wp).cy = 34 * dpi / 96;
            }
            return 0;
        }
        CB_SETCURSEL => {
            let res = silent_call_orig(orig, hwnd, message, wparam, lparam);
            let cur = SendMessageW(hwnd, CB_GETCURSEL, 0, 0).max(0) as f32;
            if let Ok(mut anim) = (*cell).try_borrow_mut() {
                anim.seg_pos.set_target(cur);
                if IsWindowVisible(hwnd) != 0 && animations_enabled() {
                    anim.clock.reset();
                    SetTimer(hwnd, ANIM_TIMER_ID, 8, None);
                } else {
                    anim.seg_pos.snap(cur);
                }
            }
            InvalidateRect(hwnd, null(), 0);
            return res;
        }
        CB_ADDSTRING | CB_RESETCONTENT | WM_ENABLE => {
            return silent_call_orig(orig, hwnd, message, wparam, lparam);
        }
        WM_SETFONT => {
            let res = silent_call_orig(orig, hwnd, message, wparam, lparam);
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            SendMessageW(
                hwnd,
                CB_SETITEMHEIGHT,
                (-1isize) as usize,
                (28 * dpi / 96) as isize,
            );
            return res;
        }
        WM_MOUSEMOVE => {
            let mut r = RECT::default();
            GetClientRect(hwnd, &mut r);
            let w = (r.right - r.left).max(1);
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            let (items, _) = combo_items(hwnd);
            let x = (lparam as i16) as i32;
            let seg = if uses_segmented_track(&items, w * 96 / dpi) {
                Some(((x.clamp(0, w - 1) as usize) * items.len()) / (w as usize))
            } else {
                None
            };
            let mut repaint_now = false;
            if let Ok(mut anim) = (*cell).try_borrow_mut() {
                start_leave_tracking(hwnd, &mut anim.tracking);
                if anim.hovered_seg != seg {
                    anim.hovered_seg = seg;
                    repaint_now = true;
                }
                if (anim.hover.target - 1.0).abs() > 0.01 {
                    anim.hover.set_target(1.0);
                    if IsWindowVisible(hwnd) != 0 && animations_enabled() {
                        anim.clock.reset();
                        SetTimer(hwnd, ANIM_TIMER_ID, 8, None);
                    } else {
                        anim.hover.snap(1.0);
                        repaint_now = true;
                    }
                }
            }
            if repaint_now {
                InvalidateRect(hwnd, null(), 0);
            }
            return 0;
        }
        WM_MOUSELEAVE => {
            if let Ok(mut anim) = (*cell).try_borrow_mut() {
                anim.tracking = false;
                anim.hovered_seg = None;
                anim.hover.set_target(0.0);
                if IsWindowVisible(hwnd) != 0 && animations_enabled() {
                    anim.clock.reset();
                    SetTimer(hwnd, ANIM_TIMER_ID, 8, None);
                } else {
                    anim.hover.snap(0.0);
                }
            }
            InvalidateRect(hwnd, null(), 0);
            return 0;
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            if IsWindowEnabled(hwnd) == 0 {
                return 0;
            }
            let mut r = RECT::default();
            GetClientRect(hwnd, &mut r);
            let w = (r.right - r.left).max(1);
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            let (items, active) = combo_items(hwnd);
            if uses_segmented_track(&items, w * 96 / dpi) {
                SetFocus(hwnd);
                let x = ((lparam as i16) as i32).clamp(0, w - 1) as usize;
                let idx = (x * items.len() / (w as usize)).min(items.len() - 1);
                if Some(idx) != active {
                    notify_combo_selchange(hwnd, idx);
                }
            } else {
                activate_combo_popover(hwnd, cell);
            }
            return 0;
        }
        WM_KEYDOWN => match wparam as u16 {
            VK_LEFT | VK_UP => {
                step_combo_selection(hwnd, -1);
                return 0;
            }
            VK_RIGHT | VK_DOWN => {
                step_combo_selection(hwnd, 1);
                return 0;
            }
            VK_SPACE | VK_F4 | VK_RETURN => {
                let mut r = RECT::default();
                GetClientRect(hwnd, &mut r);
                let w = (r.right - r.left).max(1);
                let dpi = GetDpiForWindow(hwnd).max(96) as i32;
                let (items, _) = combo_items(hwnd);
                if uses_segmented_track(&items, w * 96 / dpi) {
                    let next = (SendMessageW(hwnd, CB_GETCURSEL, 0, 0).max(0) as usize + 1)
                        % items.len().max(1);
                    notify_combo_selchange(hwnd, next);
                } else {
                    activate_combo_popover(hwnd, cell);
                }
                return 0;
            }
            _ => {}
        },
        WM_SYSKEYDOWN if wparam as u16 == VK_DOWN => {
            activate_combo_popover(hwnd, cell);
            return 0;
        }
        WM_SETFOCUS | WM_KILLFOCUS => {
            let res = silent_call_orig(orig, hwnd, message, wparam, lparam);
            InvalidateRect(hwnd, null(), 0);
            return res;
        }
        WM_TIMER if wparam == ANIM_TIMER_ID => {
            let mut keep = false;
            if let Ok(mut anim) = (*cell).try_borrow_mut() {
                let dt = anim.clock.dt();
                let h_mov = anim.hover.step(dt, 420.0, 28.0);
                let s_mov = anim.seg_pos.step(dt, 460.0, 30.0);
                keep = h_mov || s_mov;
            }
            if !keep {
                KillTimer(hwnd, ANIM_TIMER_ID);
            }
            InvalidateRect(hwnd, null(), 0);
            return 0;
        }
        WM_PRINTCLIENT => {
            if let Ok(anim) = (*cell).try_borrow() {
                paint_combo_dc(hwnd, wparam as HDC, &anim);
            }
            return 0;
        }
        WM_PAINT => {
            paint_buffered(hwnd, |dc, _| {
                if let Ok(anim) = (*cell).try_borrow() {
                    paint_combo_dc(hwnd, dc, &anim);
                }
            });
            return 0;
        }
        WM_NCDESTROY => {
            KillTimer(hwnd, ANIM_TIMER_ID);
            let _ = uninstall_wnd_hook::<RefCell<ComboAnim>>(hwnd);
            return CallWindowProcW(orig, hwnd, message, wparam, lparam);
        }
        _ => {}
    }
    CallWindowProcW(orig, hwnd, message, wparam, lparam)
}
