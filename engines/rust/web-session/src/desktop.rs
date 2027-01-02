use std::collections::HashSet;
use std::io::Cursor;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use bytes::Bytes;
use image::codecs::jpeg::JpegEncoder;
use image::ColorType;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use webrtc::data_channel::RTCDataChannel;

#[cfg(windows)]
pub fn interactive_desktop() -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::{
        CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
    };
    unsafe {
        let handle = OpenInputDesktop(0, 0, 1);
        if handle.is_null() {
            return false;
        }
        let mut name = [0u16; 64];
        let mut size = 0u32;
        let ok = GetUserObjectInformationW(
            handle,
            UOI_NAME as i32,
            name.as_mut_ptr() as *mut _,
            (name.len() * 2) as u32,
            &mut size,
        );
        CloseDesktop(handle);
        if ok == 0 {
            return false;
        }
        let nul = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let decoded = String::from_utf16_lossy(&name[..nul]);
        decoded.eq_ignore_ascii_case("Default")
    }
}

#[cfg(not(windows))]
pub fn interactive_desktop() -> bool {
    false
}

#[cfg(windows)]
fn capture_rgb_scaled(max_w: usize, max_h: usize) -> Result<(usize, usize, Vec<u8>), String> {
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SetProcessDPIAware, SM_CXSCREEN, SM_CYSCREEN,
    };

    unsafe {
        SetProcessDPIAware();
        let w = GetSystemMetrics(SM_CXSCREEN);
        let h = GetSystemMetrics(SM_CYSCREEN);
        if w <= 0 || h <= 0 || (w as u64) * (h as u64) > 64_000_000 {
            return Err("invalid display".to_string());
        }
        let screen_dc = GetDC(std::ptr::null_mut());
        if screen_dc.is_null() {
            return Err("GetDC failed".to_string());
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return Err("CreateCompatibleDC failed".to_string());
        }
        let bmp = CreateCompatibleBitmap(screen_dc, w, h);
        if bmp.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return Err("CreateCompatibleBitmap failed".to_string());
        }
        let old = SelectObject(mem_dc, bmp as _);
        if old.is_null() {
            DeleteObject(bmp as _);
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return Err("SelectObject failed".to_string());
        }
        let blt_ok = BitBlt(mem_dc, 0, 0, w, h, screen_dc, 0, 0, SRCCOPY);
        let restored = SelectObject(mem_dc, old);
        if blt_ok == 0 || restored.is_null() {
            DeleteDC(mem_dc);
            DeleteObject(bmp as _);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return Err("desktop bitmap capture failed".to_string());
        }

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down BGRA
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [std::mem::zeroed()],
        };
        let sw = usize::try_from(w).map_err(|_| "invalid desktop width".to_string())?;
        let sh = usize::try_from(h).map_err(|_| "invalid desktop height".to_string())?;
        if sw == 0 || sh == 0 || sw > 16384 || sh > 16384 {
            DeleteObject(bmp as _);
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            return Err("desktop capture dimensions out of range".to_string());
        }
        let bgra_len = sw
            .checked_mul(sh)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| "desktop capture buffer overflow".to_string())?;
        let mut bgra = vec![0u8; bgra_len];
        let lines = GetDIBits(
            mem_dc,
            bmp,
            0,
            h as u32,
            bgra.as_mut_ptr() as *mut _,
            &mut bmi,
            DIB_RGB_COLORS,
        );
        DeleteObject(bmp as _);
        DeleteDC(mem_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);
        if lines != h {
            return Err("GetDIBits failed".to_string());
        }

        let scale = 1.0_f64.min((max_w as f64 / sw as f64).min(max_h as f64 / sh as f64));
        let dw = ((sw as f64 * scale) as usize).max(1);
        let dh = ((sh as f64 * scale) as usize).max(1);
        let rgb_len = dw
            .checked_mul(dh)
            .and_then(|n| n.checked_mul(3))
            .ok_or_else(|| "desktop scaled buffer overflow".to_string())?;
        let mut rgb = vec![0u8; rgb_len];
        for y in 0..dh {
            let src_row = (y * sh / dh) * sw * 4;
            let dst_row = y * dw * 3;
            for x in 0..dw {
                let si = src_row + (x * sw / dw) * 4;
                let di = dst_row + x * 3;
                rgb[di] = bgra[si + 2];
                rgb[di + 1] = bgra[si + 1];
                rgb[di + 2] = bgra[si];
            }
        }
        Ok((dw, dh, rgb))
    }
}

#[cfg(not(windows))]
fn capture_rgb_scaled(_max_w: usize, _max_h: usize) -> Result<(usize, usize, Vec<u8>), String> {
    Err("unsupported platform".to_string())
}

fn encode_jpeg(rgb: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(Vec::new());
    let mut enc = JpegEncoder::new_with_quality(&mut out, quality);
    enc.encode(rgb, width, height, ColorType::Rgb8.into())
        .map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

pub async fn stream_frames(
    mut cancel_rx: watch::Receiver<bool>,
    dc: Arc<RTCDataChannel>,
) -> Result<(), String> {
    let mut interval = tokio::time::interval(Duration::from_millis(180));
    let mut previous = [0u8; 32];
    loop {
        tokio::select! {
            _ = cancel_rx.changed() => {
                if *cancel_rx.borrow() {
                    return Ok(());
                }
            }
            _ = interval.tick() => {}
        }
        if !interactive_desktop() {
            return Err("desktop locked or switched".to_string());
        }
        if dc.buffered_amount().await > 65_536 {
            continue;
        }
        let (w, h, rgb) = tokio::task::spawn_blocking(|| capture_rgb_scaled(1280, 800))
            .await
            .map_err(|e| e.to_string())??;

        let sum: [u8; 32] = Sha256::digest(&rgb).into();
        if sum == previous {
            continue;
        }
        let mut jpg = encode_jpeg(&rgb, w as u32, h as u32, 65)?;
        if jpg.len() > 524_288 {
            jpg = encode_jpeg(&rgb, w as u32, h as u32, 38)?;
        }
        if jpg.len() > 524_288 {
            previous = sum;
            continue;
        }
        dc.send_text(format!(r#"{{"size":{}}}"#, jpg.len()))
            .await
            .map_err(|e| e.to_string())?;
        for chunk in jpg.chunks(16_384) {
            dc.send(&Bytes::copy_from_slice(chunk))
                .await
                .map_err(|e| e.to_string())?;
        }
        previous = sum;
    }
}

#[cfg(windows)]
fn send_mouse(flags: u32, x: i32, y: i32, data: u32) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEINPUT,
    };
    unsafe {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: x,
                    dy: y,
                    mouseData: data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(windows))]
fn send_mouse(_flags: u32, _x: i32, _y: i32, _data: u32) {}

#[cfg(windows)]
fn send_key(vk: u16, scan: u16, flags: u32) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    };
    unsafe {
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(windows))]
fn send_key(_vk: u16, _scan: u16, _flags: u32) {}

fn virtual_key_ext(code: &str) -> (u16, bool) {
    if code.len() == 4 && code.starts_with("Key") {
        let b = code.as_bytes()[3];
        if b.is_ascii_uppercase() {
            return (b as u16, false);
        }
    }
    if code.len() == 6 && code.starts_with("Digit") {
        let b = code.as_bytes()[5];
        if b.is_ascii_digit() {
            return (b as u16, false);
        }
    }
    if code.len() == 7 && code.starts_with("Numpad") {
        let b = code.as_bytes()[6];
        if b.is_ascii_digit() {
            return (96 + u16::from(b - b'0'), false);
        }
    }
    if let Some(rest) = code.strip_prefix('F') {
        if let Ok(n) = rest.parse::<u16>() {
            if (1..=24).contains(&n) {
                return (111 + n, false);
            }
        }
    }
    match code {
        "Enter" => (13, false),
        "NumpadEnter" => (13, true),
        "Escape" => (27, false),
        "Backspace" => (8, false),
        "Tab" => (9, false),
        "CapsLock" => (20, false),
        "NumLock" => (144, true),
        "ScrollLock" => (145, false),
        "Pause" => (19, false),
        "PrintScreen" => (44, true),
        "Space" => (32, false),
        "Delete" => (46, true),
        "Insert" => (45, true),
        "ArrowLeft" => (37, true),
        "ArrowUp" => (38, true),
        "ArrowRight" => (39, true),
        "ArrowDown" => (40, true),
        "Home" => (36, true),
        "End" => (35, true),
        "PageUp" => (33, true),
        "PageDown" => (34, true),
        "MetaLeft" | "OSLeft" => (91, true),
        "MetaRight" | "OSRight" => (92, true),
        "ContextMenu" => (93, true),
        "ShiftLeft" => (160, false),
        "ShiftRight" => (161, false),
        "ControlLeft" => (162, false),
        "ControlRight" => (163, true),
        "AltLeft" => (164, false),
        "AltRight" => (165, true),
        "NumpadMultiply" => (106, false),
        "NumpadAdd" => (107, false),
        "NumpadComma" | "NumpadSeparator" => (108, false),
        "NumpadSubtract" => (109, false),
        "NumpadDecimal" => (110, false),
        "NumpadDivide" => (111, true),
        "Minus" => (189, false),
        "Equal" => (187, false),
        "BracketLeft" => (219, false),
        "BracketRight" => (221, false),
        "Backslash" | "IntlBackslash" => (220, false),
        "Semicolon" => (186, false),
        "Quote" => (222, false),
        "Backquote" => (192, false),
        "Comma" => (188, false),
        "Period" => (190, false),
        "Slash" => (191, false),
        _ => (0, false),
    }
}

#[cfg(test)]
fn virtual_key(code: &str) -> u16 {
    virtual_key_ext(code).0
}

fn physical_key(vk: u16, extended: bool, up: bool) {
    let mut flags = if up { 2 } else { 0 };
    if extended || (33..=40).contains(&vk) || vk == 45 || vk == 46 || vk == 163 || vk == 165 {
        flags |= 1;
    }
    send_key(vk, 0, flags);
}

const BUTTONS: [[u32; 2]; 3] = [[2, 4], [32, 64], [8, 16]];

pub trait InputSink: Send + Sync {
    fn handle(&self, data: &[u8]);
    fn release(&self);
}

const INPUT_IDLE_RELEASE_TIMEOUT: Duration = Duration::from_secs(30);

pub struct DesktopInput {
    inner: Arc<Mutex<DesktopInputState>>,
    wake: Arc<Condvar>,
    watchdog: Option<thread::JoinHandle<()>>,
}

struct DesktopInputState {
    held: HashSet<(u16, bool)>,
    buttons: [bool; 3],
    stopped: bool,
    last_activity: Option<Instant>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct InputMessage {
    #[serde(default, rename = "type", alias = "Type")]
    kind: String,
    #[serde(default, alias = "Code")]
    code: String,
    #[serde(default, alias = "Text")]
    text: String,
    #[serde(default, alias = "X")]
    x: f64,
    #[serde(default, alias = "Y")]
    y: f64,
    #[serde(default, alias = "Button")]
    button: i32,
    #[serde(default, alias = "Delta")]
    delta: i32,
}

impl DesktopInput {
    pub fn new() -> Self {
        let inner = Arc::new(Mutex::new(DesktopInputState {
            held: HashSet::new(),
            buttons: [false; 3],
            stopped: false,
            last_activity: None,
        }));
        let wake = Arc::new(Condvar::new());
        let watchdog_inner = Arc::clone(&inner);
        let watchdog_wake = Arc::clone(&wake);
        let watchdog = thread::Builder::new()
            .name("web-session-input-watchdog".into())
            .spawn(move || {
                let Ok(mut st) = watchdog_inner.lock() else {
                    return;
                };
                loop {
                    if st.stopped {
                        break;
                    }
                    let Ok((guard, _)) =
                        watchdog_wake.wait_timeout(st, Duration::from_secs(5))
                    else {
                        break;
                    };
                    st = guard;
                    if st.stopped {
                        break;
                    }
                    Self::release_if_idle_locked(
                        &mut st,
                        Instant::now(),
                        INPUT_IDLE_RELEASE_TIMEOUT,
                    );
                }
            })
            .ok();
        Self {
            inner,
            wake,
            watchdog,
        }
    }

    fn release_if_idle_locked(st: &mut DesktopInputState, now: Instant, timeout: Duration) -> bool {
        let has_held = !st.held.is_empty() || st.buttons.iter().any(|&b| b);
        if !has_held {
            return false;
        }
        if let Some(last) = st.last_activity {
            if now.saturating_duration_since(last) >= timeout {
                Self::release_locked(st);
                st.last_activity = None;
                return true;
            }
        }
        false
    }

    fn release_locked(st: &mut DesktopInputState) {
        for (vk, ext) in st.held.drain() {
            physical_key(vk, ext, true);
        }
        for (i, held) in st.buttons.iter_mut().enumerate() {
            if *held {
                send_mouse(BUTTONS[i][1], 0, 0, 0);
                *held = false;
            }
        }
    }

    pub fn stop(&self) {
        if let Ok(mut st) = self.inner.lock() {
            st.stopped = true;
            st.last_activity = None;
            Self::release_locked(&mut st);
        }
        self.wake.notify_all();
    }
}

impl Drop for DesktopInput {
    fn drop(&mut self) {
        self.stop();
        if let Some(handle) = self.watchdog.take() {
            let _ = handle.join();
        }
    }
}

impl InputSink for DesktopInput {
    fn release(&self) {
        if let Ok(mut st) = self.inner.lock() {
            Self::release_locked(&mut st);
        }
    }

    fn handle(&self, data: &[u8]) {
        let Ok(v) = serde_json::from_slice::<InputMessage>(data) else {
            return;
        };
        let Ok(mut st) = self.inner.lock() else {
            return;
        };
        if st.stopped || !interactive_desktop() {
            return;
        }
        st.last_activity = Some(Instant::now());
        match v.kind.as_str() {
            "release" => {
                Self::release_locked(&mut st);
                st.last_activity = None;
            }
            "heartbeat" => {}
            "move" | "down" | "up" => {
                if !(0.0..=1.0).contains(&v.x) || !(0.0..=1.0).contains(&v.y) {
                    return;
                }
                send_mouse(
                    0x8001,
                    (v.x * 65535.0).round() as i32,
                    (v.y * 65535.0).round() as i32,
                    0,
                );
                if v.kind == "move" || v.button < 0 || (v.button as usize) >= BUTTONS.len() {
                    return;
                }
                let btn = v.button as usize;
                if v.kind == "down" && !st.buttons[btn] {
                    st.buttons[btn] = true;
                    send_mouse(BUTTONS[btn][0], 0, 0, 0);
                }
                if v.kind == "up" && st.buttons[btn] {
                    st.buttons[btn] = false;
                    send_mouse(BUTTONS[btn][1], 0, 0, 0);
                }
            }
            "wheel" => {
                if v.delta == 1 || v.delta == -1 {
                    send_mouse(0x0800, 0, 0, (v.delta * 120) as u32);
                }
            }
            "keydown" | "keyup" => {
                let (vk, ext) = virtual_key_ext(&v.code);
                if vk == 0 {
                    return;
                }
                if v.kind == "keydown" {
                    physical_key(vk, ext, false);
                    st.held.insert((vk, ext));
                } else if st.held.remove(&(vk, ext)) {
                    physical_key(vk, ext, true);
                }
            }
            "text" => {
                let Some(units) = sanitize_text_input_utf16(&v.text) else {
                    return;
                };
                for u in units {
                    match u {
                        0x0A => {
                            physical_key(13, false, false);
                            physical_key(13, false, true);
                        }
                        0x09 => {
                            physical_key(9, false, false);
                            physical_key(9, false, true);
                        }
                        _ => {
                            send_key(0, u, 4);
                            send_key(0, u, 6);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

/// Normalizes `\r\n` -> `\n`, enforces the 256 UTF-16 code-unit cap, preserves `\n` (0x0A)
/// and `\t` (0x09), and rejects other control characters (`< 32` and `0x7F`).
fn sanitize_text_input_utf16(text: &str) -> Option<Vec<u16>> {
    let normalized = text.replace("\r\n", "\n");
    let units: Vec<u16> = normalized.encode_utf16().collect();
    if units.len() > 256 {
        return None;
    }
    Some(
        units
            .into_iter()
            .filter(|&u| u == 0x09 || u == 0x0A || (u >= 32 && u != 0x7f))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_watchdog_releases_idle_keys_and_buttons() {
        let now = Instant::now();
        let mut st = DesktopInputState {
            held: [(65u16, false)].into_iter().collect(),
            buttons: [true, false, false],
            stopped: false,
            last_activity: Some(now),
        };
        assert!(!DesktopInput::release_if_idle_locked(
            &mut st,
            now + Duration::from_secs(10),
            INPUT_IDLE_RELEASE_TIMEOUT
        ));
        assert!(!st.held.is_empty());

        assert!(DesktopInput::release_if_idle_locked(
            &mut st,
            now + Duration::from_secs(31),
            INPUT_IDLE_RELEASE_TIMEOUT
        ));
        assert!(st.held.is_empty());
        assert!(!st.buttons[0]);
    }

    #[test]
    fn desktop_input_drop_wakes_watchdog_immediately() {
        let input = DesktopInput::new();
        let start = Instant::now();
        drop(input);
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "DesktopInput drop blocked for {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn text_input_preserves_newlines_and_tabs_and_filters_other_controls() {
        let input = "line1\r\n\tline2\n\x00\x07\x1b\x7f中文";
        let units = sanitize_text_input_utf16(input).expect("within limit");
        let decoded = String::from_utf16(&units).expect("valid utf-16");
        assert_eq!(decoded, "line1\n\tline2\n中文");

        // Standalone CR is stripped while CRLF becomes LF.
        let cr_only = sanitize_text_input_utf16("a\rb\r\nc").unwrap();
        assert_eq!(String::from_utf16(&cr_only).unwrap(), "ab\nc");

        // Over 256 UTF-16 units is rejected.
        let too_long = "a".repeat(257);
        assert!(sanitize_text_input_utf16(&too_long).is_none());
    }

    #[test]
    fn virtual_key_maps_numpad_win_capslock_printscreen_and_context_menu() {
        for d in 0u16..=9 {
            assert_eq!(virtual_key_ext(&format!("Numpad{d}")), (96 + d, false));
        }
        assert_eq!(virtual_key_ext("NumpadMultiply"), (106, false));
        assert_eq!(virtual_key_ext("NumpadAdd"), (107, false));
        assert_eq!(virtual_key_ext("NumpadSubtract"), (109, false));
        assert_eq!(virtual_key_ext("NumpadDecimal"), (110, false));
        assert_eq!(virtual_key_ext("NumpadDivide"), (111, true));
        assert_eq!(virtual_key_ext("Enter"), (13, false));
        assert_eq!(virtual_key_ext("NumpadEnter"), (13, true));
        assert_eq!(virtual_key_ext("MetaLeft"), (91, true));
        assert_eq!(virtual_key_ext("MetaRight"), (92, true));
        assert_eq!(virtual_key_ext("ContextMenu"), (93, true));
        assert_eq!(virtual_key_ext("CapsLock"), (20, false));
        assert_eq!(virtual_key_ext("PrintScreen"), (44, true));
        assert_eq!(virtual_key("Numpad5"), 101);
    }
}
