use crate::profile_settings::StreamExtras;
use std::{mem, ptr::null};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::BST_CHECKED, WindowsAndMessaging::*},
};

use super::system::wide;

const KEYS: u16 = 611;
const COLOR: u16 = 612;
const DEADZONE: u16 = 613;
const SCALE: u16 = 614;
const GATHER: u16 = 620;
const PERFORMANCE: u16 = 621;
const FRAME_PACING: u16 = 622;
const QUALITY: u16 = 623;
const MUTE: u16 = 624;
const YUV444: u16 = 625;
const MULTI: u16 = 626;
const BACKGROUND: u16 = 627;
const SWAP: u16 = 628;
const VIRTUAL: u16 = 629;
const AUTO_MICROPHONE: u16 = 630;

struct Change {
    profile: StreamExtras,
    applied: bool,
}

pub(crate) unsafe fn edit_profile(owner: HWND, extras: &StreamExtras) -> Option<StreamExtras> {
    let mut change = Change {
        profile: extras.clone(),
        applied: false,
    };
    let template = template();
    DialogBoxIndirectParamW(
        GetModuleHandleW(null()),
        template.as_ptr().cast(),
        owner,
        Some(window_proc),
        (&mut change as *mut Change) as LPARAM,
    );
    change.applied.then_some(change.profile)
}

unsafe extern "system" fn window_proc(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    match message {
        WM_INITDIALOG => {
            SetWindowLongPtrW(dialog, GWLP_USERDATA, lparam);
            if let Some(change) = (lparam as *mut Change).as_ref() {
                initialize(dialog, &change.profile);
            }
            1
        }
        WM_COMMAND if wparam as i32 == IDOK => {
            if let Some(change) = (GetWindowLongPtrW(dialog, GWLP_USERDATA) as *mut Change).as_mut()
            {
                apply(dialog, &mut change.profile);
                change.applied = true;
            }
            EndDialog(dialog, IDOK as isize);
            1
        }
        WM_COMMAND if wparam as i32 == IDCANCEL => {
            EndDialog(dialog, IDCANCEL as isize);
            1
        }
        _ => 0,
    }
}

unsafe fn initialize(dialog: HWND, profile: &StreamExtras) {
    let options = |id, values: &[&str], index| {
        let control = GetDlgItem(dialog, i32::from(id));
        for label in values {
            SendMessageW(control, CB_ADDSTRING, 0, wide(label).as_ptr() as LPARAM);
        }
        SendMessageW(control, CB_SETCURSEL, index, 0);
    };
    let index =
        |values: &[&str], value| values.iter().position(|entry| *entry == value).unwrap_or(0);
    options(
        KEYS,
        &["留在本机", "全屏时发送到远端", "总是发送到远端"],
        index(&StreamExtras::KEY_MODES, &profile.capture_system_keys),
    );
    options(
        COLOR,
        &["自动", "视频常用范围", "完整范围"],
        index(&StreamExtras::COLOR_RANGES, &profile.color_range),
    );
    let deadzone: Vec<_> = (0..=20).map(|percent| format!("{percent}%")).collect();
    let deadzone: Vec<_> = deadzone.iter().map(String::as_str).collect();
    options(
        DEADZONE,
        &deadzone,
        profile.gamepad_deadzone_percent.min(20) as usize,
    );
    let scale: Vec<_> = StreamExtras::SCALES
        .iter()
        .map(|&percent| {
            if percent == 0 {
                "保持 Windows 设置".into()
            } else {
                format!("{percent}%")
            }
        })
        .collect();
    let scale: Vec<_> = scale.iter().map(String::as_str).collect();
    options(
        SCALE,
        &scale,
        StreamExtras::SCALES
            .iter()
            .position(|&value| value == profile.display_scale_percent)
            .unwrap_or(0),
    );
    for (id, value) in [
        (GATHER, profile.gather_windows),
        (PERFORMANCE, profile.show_performance_overlay),
        (FRAME_PACING, profile.frame_pacing),
        (QUALITY, profile.hold_quality_on_loss),
        (MUTE, profile.mute_on_focus_loss),
        (YUV444, profile.enable_yuv444),
        (MULTI, profile.multi_controller),
        (BACKGROUND, profile.background_gamepad),
        (SWAP, profile.swap_gamepad_face_buttons),
        (VIRTUAL, profile.show_virtual_gamepad),
        (AUTO_MICROPHONE, profile.auto_microphone_on_demand),
    ] {
        SendMessageW(
            GetDlgItem(dialog, i32::from(id)),
            BM_SETCHECK,
            usize::from(value),
            0,
        );
    }
}

unsafe fn apply(dialog: HWND, profile: &mut StreamExtras) {
    let checked = |id| {
        SendMessageW(GetDlgItem(dialog, i32::from(id)), BM_GETCHECK, 0, 0) == BST_CHECKED as isize
    };
    let selected = |id| {
        usize::try_from(SendMessageW(
            GetDlgItem(dialog, i32::from(id)),
            CB_GETCURSEL,
            0,
            0,
        ))
        .unwrap_or(0)
    };
    if let Some(value) = StreamExtras::KEY_MODES.get(selected(KEYS)) {
        profile.capture_system_keys = (*value).into();
    }
    if let Some(value) = StreamExtras::COLOR_RANGES.get(selected(COLOR)) {
        profile.color_range = (*value).into();
    }
    if let Some(value) = StreamExtras::SCALES.get(selected(SCALE)) {
        profile.display_scale_percent = *value;
    }
    profile.gamepad_deadzone_percent = selected(DEADZONE).min(20) as u8;
    profile.gather_windows = checked(GATHER);
    profile.show_performance_overlay = checked(PERFORMANCE);
    profile.frame_pacing = checked(FRAME_PACING);
    profile.hold_quality_on_loss = checked(QUALITY);
    profile.mute_on_focus_loss = checked(MUTE);
    profile.enable_yuv444 = checked(YUV444);
    profile.multi_controller = checked(MULTI);
    profile.background_gamepad = checked(BACKGROUND);
    profile.swap_gamepad_face_buttons = checked(SWAP);
    profile.show_virtual_gamepad = checked(VIRTUAL);
    profile.auto_microphone_on_demand = checked(AUTO_MICROPHONE);
}

struct Control {
    class: u16,
    id: u16,
    style: u32,
    position: [u16; 4],
    text: &'static str,
}

fn template() -> Vec<u32> {
    const BUTTON: u16 = 0x80;
    const STATIC: u16 = 0x82;
    const COMBO: u16 = 0x85;
    let label = |text, position| Control {
        class: STATIC,
        id: u16::MAX,
        style: 0,
        position,
        text,
    };
    let combo = |id, position| Control {
        class: COMBO,
        id,
        style: CBS_DROPDOWNLIST as u32 | WS_VSCROLL | WS_TABSTOP,
        position,
        text: "",
    };
    let check = |id, text, position| Control {
        class: BUTTON,
        id,
        style: BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
        position,
        text,
    };
    let width = 355;
    let controls = [
        label("调整当前选中设备的连接偏好。", [12, 10, 329, 16]),
        label("系统快捷键", [12, 37, 92, 12]),
        combo(KEYS, [97, 34, 239, 102]),
        label("色彩范围", [12, 60, 92, 12]),
        combo(COLOR, [97, 57, 239, 102]),
        label("远端 Windows 显示缩放", [12, 83, 102, 12]),
        combo(SCALE, [120, 80, 216, 125]),
        label("手柄摇杆死区", [12, 106, 92, 12]),
        combo(DEADZONE, [97, 103, 239, 125]),
        check(GATHER, "将远端窗口集中到当前屏幕", [12, 139, 168, 14]),
        check(PERFORMANCE, "显示实时性能", [184, 139, 161, 14]),
        check(FRAME_PACING, "减少画面抖动", [12, 161, 168, 14]),
        check(QUALITY, "丢包时保持画质", [184, 161, 161, 14]),
        check(MUTE, "离开远控窗口时静音", [12, 183, 168, 14]),
        check(YUV444, "让彩色文字更清晰（4:4:4）", [184, 183, 161, 14]),
        check(MULTI, "允许多个手柄", [12, 205, 168, 14]),
        check(BACKGROUND, "切换窗口后仍可使用手柄", [184, 205, 161, 14]),
        check(SWAP, "交换手柄 A/B 与 X/Y", [12, 227, 168, 14]),
        check(VIRTUAL, "在画面上显示虚拟手柄", [184, 227, 161, 14]),
        check(
            AUTO_MICROPHONE,
            "远端需要时自动共享麦克风",
            [12, 249, 168, 14],
        ),
        Control {
            class: BUTTON,
            id: IDOK as u16,
            style: WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
            position: [197, 278, 68, 18],
            text: "应用",
        },
        Control {
            class: BUTTON,
            id: IDCANCEL as u16,
            style: WS_TABSTOP,
            position: [271, 278, 68, 18],
            text: "取消",
        },
    ];
    let dword =
        |words: &mut Vec<u16>, value: u32| words.extend([value as u16, (value >> 16) as u16]);
    let mut words = Vec::new();
    dword(
        &mut words,
        WS_POPUP
            | WS_CAPTION
            | WS_SYSMENU
            | DS_MODALFRAME as u32
            | DS_SETFONT as u32
            | DS_CENTER as u32,
    );
    dword(&mut words, 0);
    words.extend([controls.len() as u16, 0, 0, width, 310, 0, 0]);
    words.extend(wide("PiuLink · 高级连接设置"));
    words.push(9);
    words.extend(wide("Segoe UI"));
    for control in controls {
        if words.len() % 2 != 0 {
            words.push(0);
        }
        dword(&mut words, WS_CHILD | WS_VISIBLE | control.style);
        dword(&mut words, 0);
        words.extend(control.position);
        words.extend([control.id, u16::MAX, control.class]);
        words.extend(wide(control.text));
        words.push(0);
    }
    if words.len() % 2 != 0 {
        words.push(0);
    }
    let mut bytes = Vec::with_capacity(words.len() * mem::size_of::<u16>());
    for word in words {
        bytes.extend(word.to_le_bytes());
    }
    bytes
        .chunks_exact(4)
        .map(|word| u32::from_le_bytes(word.try_into().unwrap()))
        .collect()
}
