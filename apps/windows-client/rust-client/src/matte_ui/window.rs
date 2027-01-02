use std::path::{Path, PathBuf};
use std::ptr::null;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};
use std::time::Duration;

use dioxus::desktop::tao::platform::windows::WindowExtWindows;
use dioxus::desktop::tao::window::{Icon as TaoIcon, Theme};
use dioxus::desktop::{window, Config, LogicalSize, WindowBuilder, WindowCloseBehaviour};
use dioxus::prelude::*;
use tokio::sync::mpsc as tokio_mpsc;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_VendorMicrosoft,
    GUID_WICPixelFormat32bppRGBA, IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED,
};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SW_SHOWNORMAL};

use crate::commands::Prompt;
use crate::settings::{self};
use crate::window::wide;

use super::app::App;
use super::types::*;

pub(super) struct InstanceMutex(windows_sys::Win32::Foundation::HANDLE);

impl Drop for InstanceMutex {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CloseHandle(self.0) };
        }
    }
}

unsafe extern "system" fn activation_proc(
    hwnd: HWND, message: u32, wparam: usize, lparam: isize, id: usize, data: usize,
) -> isize {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
        use windows_sys::Win32::UI::WindowsAndMessaging::WM_NCDESTROY;
        let sender = data as *mut tokio_mpsc::UnboundedSender<UiEvent>;
        if message == windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE
            && crate::tray::exit_requested()
            && (*sender).send(UiEvent::ExitFromTray).is_ok()
        {
            return 0;
        }
        if message == crate::window::ACTIVATE {
            if wparam == 1 { let _ = (*sender).send(UiEvent::OpenHostAccess); }
            return 0;
        }
        if message == WM_NCDESTROY {
            windows_sys::Win32::UI::WindowsAndMessaging::RemovePropW(hwnd, WINDOW_MARKER);
            RemoveWindowSubclass(hwnd, Some(activation_proc), id);
            drop(Box::from_raw(sender));
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }))
    .unwrap_or_else(|_| windows_sys::Win32::UI::Shell::DefSubclassProc(hwnd, message, wparam, lparam))
}

pub(super) const WINDOW_MARKER: windows_sys::core::PCWSTR = windows_sys::w!("PiuLink.NativeController.Window");

unsafe extern "system" fn find_controller(hwnd: HWND, result: isize) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if !windows_sys::Win32::UI::WindowsAndMessaging::GetPropW(hwnd, WINDOW_MARKER).is_null() {
            *(result as *mut HWND) = hwnd;
            return 0;
        }
        1
    }))
    .unwrap_or(1)
}

pub(super) fn install_activation_handler(hwnd: HWND, tx: tokio_mpsc::UnboundedSender<UiEvent>) {
    let sender = Box::into_raw(Box::new(tx));
    unsafe {
        if windows_sys::Win32::UI::Shell::SetWindowSubclass(hwnd, Some(activation_proc), 1, sender as usize) == 0 {
            drop(Box::from_raw(sender));
        } else {
            windows_sys::Win32::UI::WindowsAndMessaging::SetPropW(hwnd, WINDOW_MARKER, 1usize as _);
        }
    }
}

#[cfg(test)]
mod activation_tests {
    use super::super::modals_connection::derive_device_name;
    use super::super::state::MatteUiState;
    use super::*;

    #[test]
    fn dismissing_ssh_stops_the_live_terminal() {
        let (tx, _) = tokio_mpsc::unbounded_channel();
        let mut state = MatteUiState::new(PathBuf::new(), tx, false);
        state.open_ssh_device("device-A");
        let cancelled = Arc::new(AtomicBool::new(false));
        state.ssh_cancel = Some(cancelled.clone());
        state.ssh_connected = true;
        state.navigate_back_home();
        assert!(!state.ssh_connected);
        assert!(cancelled.load(Ordering::Acquire));
    }

    #[test]
    fn opening_another_ssh_device_retires_the_prior_terminal() {
        let (event_tx, _) = tokio_mpsc::unbounded_channel();
        let mut state = MatteUiState::new(PathBuf::new(), event_tx, false);
        assert!(state.open_ssh_device("device-A"));
        let (stdin, mut input) = tokio_mpsc::unbounded_channel();
        let cancel = Arc::new(AtomicBool::new(false));
        state.ssh_cancel = Some(cancel.clone());
        state.ssh_input_tx = Some(SshInputChannel(stdin));
        state.ssh_connected = true;
        state.ssh_lines.push("A terminal".into());
        let first = state.ssh_serial;
        assert!(!state.open_ssh_device("device-A"));
        assert!(state.ssh_connected);
        assert!(state.open_ssh_device("device-B"));
        assert_ne!(state.ssh_serial, first);
        assert!(cancel.load(Ordering::Acquire));
        assert!(!state.ssh_connected);
        assert_eq!(input.blocking_recv(), None);
        assert!(state.ssh_lines.is_empty());
        assert_eq!(derive_device_name("", "[2001:db8::1]:47989"), "2001:db8::1");
    }

    #[test]
    fn receiver_switch_and_stop_invalidate_queued_callbacks() {
        let (ui, _) = tokio_mpsc::unbounded_channel();
        let mut state = MatteUiState::new(PathBuf::new(), ui, false);
        let first = state.begin_receiver("A");
        let second = state.begin_receiver("B");
        assert!(first.load(Ordering::Acquire));
        assert!(!state.is_current_receiver(&first));
        assert!(state.is_current_receiver(&second));
        assert_eq!(state.receiver_device, "B");
        state.stop_receiver();
        assert!(second.load(Ordering::Acquire));
        assert!(!state.is_current_receiver(&second));
        assert!(state.receiver_port.is_none());
    }

    #[test]
    fn cancelled_operation_cannot_display_a_prompt_in_the_next_connection() {
        let (ui, _) = tokio_mpsc::unbounded_channel();
        let mut state = MatteUiState::new(PathBuf::new(), ui, false);
        state.busy = true;
        let old = state.connect_serial;
        state.cancel_active_work();
        state.busy = true;
        let prompt = || Prompt { clipboard_privacy_filter: None, id: 1, kind: "authorize".into(), host: "fixture".into(), fingerprint: String::new(),
            status: String::new(), sequence: None, text: None };
        let (tx, rx) = std_mpsc::channel();
        assert!(state.pending_for_current_work(old, prompt(), tx).is_none());
        assert_eq!(rx.recv().unwrap().decision, "cancel");
        let (tx, rx) = std_mpsc::channel();
        let current = state.pending_for_current_work(state.connect_serial, prompt(), tx);
        assert!(current.is_some());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn running_controller_receives_local_access_navigation() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, SendMessageW};
        unsafe {
            let hwnd = CreateWindowExW(0, wide("STATIC").as_ptr(), null(), 0, 0, 0, 1, 1,
                std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), null());
            assert!(!hwnd.is_null());
            let (tx, mut rx) = tokio_mpsc::unbounded_channel();
            install_activation_handler(hwnd, tx);
            let mut found: HWND = std::ptr::null_mut();
            assert_eq!(find_controller(hwnd, (&mut found as *mut HWND) as isize), 0);
            assert_eq!(found, hwnd);
            SendMessageW(hwnd, crate::window::ACTIVATE, 1, 0);
            assert!(matches!(rx.try_recv(), Ok(UiEvent::OpenHostAccess)));
            DestroyWindow(hwnd);
            assert!(rx.is_closed());
        }
    }
}

pub fn run_matte_window() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mutex_name = wide("Local\\ATIPiuLabs.PiuLink.NativeController");
    let mutex = unsafe { CreateMutexW(null(), 0, mutex_name.as_ptr()) };
    if !mutex.is_null() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe { CloseHandle(mutex) };
        let classic_name = wide("PiuLinkRustClient");
        let open_host = std::env::args_os().any(|arg| arg == "--local-access" || arg == "--host");
        for _ in 0..60 {
            let mut existing = unsafe { FindWindowW(classic_name.as_ptr(), null()) };
            if existing.is_null() {
                unsafe { windows_sys::Win32::UI::WindowsAndMessaging::EnumWindows(Some(find_controller), (&mut existing as *mut HWND) as isize) };
            }
            if !existing.is_null() {
                crate::tray::restore_and_focus_window(existing, open_host);
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        return;
    }
    let _mutex = InstanceMutex(mutex);
    let silent = std::env::args_os().any(|arg| arg == "--silent");
    if !crate::webview2_runtime::ensure_ready(silent) {
        return;
    }
    crate::tray::start();
    std::thread::spawn(|| settings::record_event("app.start"));

    let icon = load_window_icon();
    let initial_theme = match settings::load_matte_theme() {
        settings::MatteTheme::Light => Theme::Light,
        settings::MatteTheme::Dark => Theme::Dark,
        settings::MatteTheme::System => {
            if settings::system_prefers_dark() {
                Theme::Dark
            } else {
                Theme::Light
            }
        }
    };
    let (work_w, work_h) = unsafe {
        use windows_sys::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
        };
        let monitor = MonitorFromPoint(Default::default(), MONITOR_DEFAULTTOPRIMARY);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) != 0 {
            let dpi = crate::tray::effective_monitor_dpi(monitor).max(96) as f64;
            let work = info.rcWork;
            (((work.right - work.left) as f64 * 96.0 / dpi).floor(),
             ((work.bottom - work.top) as f64 * 96.0 / dpi).floor())
        } else {
            (1120.0, 760.0)
        }
    };
    let mut wb = WindowBuilder::new()
        .with_title("PiuLink")
        .with_decorations(false)
        .with_visible(!silent)
        .with_inner_size(LogicalSize::new(work_w.min(1120.0), work_h.min(760.0)))
        .with_min_inner_size(LogicalSize::new(work_w.min(880.0), work_h.min(600.0)))
        .with_theme(Some(initial_theme))
        .with_resizable(true);
    if let Some(icon) = icon {
        wb = wb.with_window_icon(Some(icon));
    }

    let data_dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("ATIPiu Labs")
        .join("PiuLink")
        .join("WebView2");
    let _ = std::fs::create_dir_all(&data_dir);

    let mut cfg = Config::new()
        .with_data_directory(data_dir)
        .with_menu(None)
        .with_window(wb);
    if std::env::var_os("PIULINK_MATTE_SMOKE").is_none() {
        cfg = cfg.with_close_behaviour(WindowCloseBehaviour::LastWindowHides);
    }

    dioxus::LaunchBuilder::desktop()
        .with_cfg(cfg)
        .launch(App);
    crate::tray::stop();
}

pub(super) fn load_window_icon() -> Option<TaoIcon> {
    let exe_ico = std::env::current_exe()
        .ok()
        .and_then(|p| std::fs::read(p.with_file_name("PiuLink.ico")).ok());
    let ico_bytes = exe_ico.as_deref().unwrap_or(EMBEDDED_ICO);
    let png_slice = extract_best_png_from_ico(ico_bytes)?;
    let (w, h, rgba) = decode_png_rgba(png_slice)?;
    TaoIcon::from_rgba(rgba, w, h).ok()
}

pub(super) fn extract_best_png_from_ico(ico: &[u8]) -> Option<&[u8]> {
    if ico.len() < 6 {
        return None;
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if ico.len() < 6 + count * 16 {
        return None;
    }
    let mut best: Option<(u32, &[u8])> = None;
    for i in 0..count {
        let entry = &ico[6 + i * 16..6 + (i + 1) * 16];
        let w = if entry[0] == 0 { 256 } else { u32::from(entry[0]) };
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        if offset.checked_add(size).is_some_and(|end| end <= ico.len()) {
            let chunk = &ico[offset..offset + size];
            if chunk.starts_with(b"\x89PNG\r\n\x1a\n") {
                let score = if w == 64 { 1000 } else if w == 48 { 900 } else { w };
                if best.is_none_or(|(best_score, _)| score > best_score) {
                    best = Some((score, chunk));
                }
            }
        }
    }
    best.map(|(_, chunk)| chunk)
}

pub(super) fn decode_png_rgba(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    struct ComInit;
    impl Drop for ComInit {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return None;
        }
        let _com = ComInit;
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory
            .CreateDecoder(&GUID_ContainerFormatPng, &GUID_VendorMicrosoft)
            .ok()?;
        decoder
            .Initialize(&stream, WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height).ok()?;
        if width == 0 || height == 0 || width > 512 || height > 512 {
            return None;
        }
        let stride = width.checked_mul(4)?;
        let total = (stride as usize).checked_mul(height as usize)?;
        let mut rgba = vec![0u8; total];
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        converter.CopyPixels(null(), stride, &mut rgba).ok()?;
        Some((width, height, rgba))
    }
}

pub(super) fn current_hwnd() -> HWND {
    window().window.hwnd() as HWND
}

pub(super) struct UrlShellSta(pub(super) bool);

impl Drop for UrlShellSta {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

pub(super) fn spawn_open_url(url: String) {
    std::thread::spawn(move || {
        let _sta = UrlShellSta(unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
        });
        let open_w = wide("open");
        let url_w = wide(&url);
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                open_w.as_ptr(),
                url_w.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            );
        }
    });
}

pub(super) fn open_external_url(url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    spawn_open_url(url.to_owned());
}

pub(super) fn host_executable(exe_path: &Path) -> Option<PathBuf> {
    Some(
        exe_path
            .parent()?
            .parent()?
            .join("PiuLink Host")
            .join("PiuLink.Host.exe"),
    )
}

pub(super) fn qr_svg_markup_sized(text: &str, px: u32) -> Option<String> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let w = code.width();
    let total = w + 8;
    let mut rects = String::new();
    for y in 0..w {
        for x in 0..w {
            if code[(x, y)] == qrcode::Color::Dark {
                rects.push_str(&format!(
                    r#"<rect x="{}" y="{}" width="1" height="1"/>"#,
                    x + 4,
                    y + 4
                ));
            }
        }
    }
    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total} {total}" width="{px}" height="{px}" shape-rendering="crispEdges"><rect width="{total}" height="{total}" fill="#ffffff"/><g fill="#24323a">{rects}</g></svg>"##
    ))
}

