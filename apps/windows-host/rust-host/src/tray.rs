//! Win32 System Tray Icon (`Shell_NotifyIconW`) + Host Status Window for `piulink-host-app.exe`.
//!
//! Only activated when launched normally (without `--silent`).
//! Exposes `dispatch_tray_command` for deterministic unit/E2E testing of every tray menu item
//! and Host Status Window button.

use anyhow::{bail, Result};
use piulink_host_core::local_access::HostRuntimeState;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

pub const CMD_OPEN_STATUS: u16 = 1001;
pub const CMD_REPAIR_DESKTOP: u16 = 1002;
pub const CMD_REFRESH_STATUS: u16 = 1003;
pub const CMD_TOGGLE_INVITE: u16 = 1004;
pub const CMD_EXIT: u16 = 1005;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayActionOutcome {
    pub command_id: u16,
    pub show_window: bool,
    pub should_exit: bool,
    pub status_summary: String,
    pub message: String,
}

/// Formats the human-readable status summary shown inside the Host Status Window.
pub fn format_host_status_summary(state: &HostRuntimeState, pipe_name: &str) -> String {
    let snap = state.snapshot_state(false, false, None, false);
    let invite_line = if snap.enabled {
        format!(
            "Invite: Enabled ({})",
            snap.link.as_deref().unwrap_or("active")
        )
    } else {
        "Invite: Disabled".to_string()
    };
    let lan = if snap.addresses.is_empty() {
        "127.0.0.1".to_string()
    } else {
        snap.addresses.join(", ")
    };
    format!(
        "PiuLink Host (Pure Rust)\r\n\
         Pipe: {pipe_name}\r\n\
         HTTP Port: {}  |  Companion: {}\r\n\
         LAN IP: {lan}\r\n\
         {invite_line}\r\n\
         Authorized Devices: {}\r\n\
         Virtual Display: {}  |  Virtual Mic: {}\r\n\
         OpenSSH: {} (port {})",
        snap.host_port,
        if snap.companion_listening {
            "Listening"
        } else {
            "Standby"
        },
        snap.authorized_device_count.unwrap_or(0),
        snap.vdd_status,
        snap.mic_status,
        snap.ssh_status,
        snap.ssh_port,
    )
}

/// Executes a Tray context menu item or Host Status Window button command against `HostRuntimeState`.
pub fn dispatch_tray_command(
    command_id: u16,
    pipe_name: &str,
    state: &Arc<Mutex<HostRuntimeState>>,
) -> Result<TrayActionOutcome> {
    let mut guard = state
        .lock()
        .map_err(|_| anyhow::anyhow!("Host state lock poisoned"))?;
    match command_id {
        CMD_OPEN_STATUS => {
            guard.refresh_probes();
            let summary = format_host_status_summary(&guard, pipe_name);
            Ok(TrayActionOutcome {
                command_id,
                show_window: true,
                should_exit: false,
                status_summary: summary,
                message: "Opened Host Status Window.".to_string(),
            })
        }
        CMD_REFRESH_STATUS => {
            guard.refresh_probes();
            let summary = format_host_status_summary(&guard, pipe_name);
            Ok(TrayActionOutcome {
                command_id,
                show_window: false,
                should_exit: false,
                status_summary: summary,
                message: "Refreshed Host status.".to_string(),
            })
        }
        CMD_TOGGLE_INVITE => {
            let msg = if guard.authority.invite_enabled() {
                guard.authority.disable_invite()?;
                "Invite disabled.".to_string()
            } else {
                let link = guard.authority.enable_invite()?;
                format!("Invite enabled: {link}")
            };
            let summary = format_host_status_summary(&guard, pipe_name);
            Ok(TrayActionOutcome {
                command_id,
                show_window: false,
                should_exit: false,
                status_summary: summary,
                message: msg,
            })
        }
        CMD_REPAIR_DESKTOP => {
            let report = guard.recovery.repair_desktop()?;
            let summary = format_host_status_summary(&guard, pipe_name);
            Ok(TrayActionOutcome {
                command_id,
                show_window: false,
                should_exit: false,
                status_summary: summary,
                message: report.message,
            })
        }
        CMD_EXIT => {
            guard.shutdown_requested.store(true, Ordering::SeqCst);
            let summary = format_host_status_summary(&guard, pipe_name);
            Ok(TrayActionOutcome {
                command_id,
                show_window: false,
                should_exit: true,
                status_summary: summary,
                message: "Host exit requested.".to_string(),
            })
        }
        other => bail!("Unknown tray command id: {other}"),
    }
}

#[cfg(windows)]
pub fn run_tray_and_status_window(
    pipe_name: String,
    state: Arc<Mutex<HostRuntimeState>>,
) -> Result<()> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW, HBRUSH};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetCursorPos, GetMessageW, GetWindowLongPtrW, KillTimer, LoadIconW,
        PostMessageW, PostQuitMessage, RegisterClassExW, SetForegroundWindow, SetTimer,
        SetWindowLongPtrW, SetWindowTextW, ShowWindow, TrackPopupMenu, TranslateMessage,
        BS_PUSHBUTTON, CW_USEDEFAULT, GWLP_USERDATA, IDI_APPLICATION, MF_SEPARATOR, MF_STRING, MSG,
        SW_HIDE, SW_SHOW, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY,
        WM_LBUTTONDBLCLK, WM_NULL, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_CHILD,
        WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_VISIBLE,
    };

    const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
    const POLL_TIMER_ID: usize = 1;
    const TRAY_ICON_ID: u32 = 1;

    struct WindowContext {
        pipe_name: String,
        state: Arc<Mutex<HostRuntimeState>>,
        status_label: HWND,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let ctx_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowContext;

            match msg {
                WM_TRAY_CALLBACK => {
                    let event = (lparam & 0xffff) as u32;
                    if event == WM_LBUTTONDBLCLK {
                        if let Some(ctx) = ctx_ptr.as_ref() {
                            if let Ok(out) =
                                dispatch_tray_command(CMD_OPEN_STATUS, &ctx.pipe_name, &ctx.state)
                            {
                                let text = wide(&out.status_summary);
                                SetWindowTextW(ctx.status_label, text.as_ptr());
                            }
                        }
                        ShowWindow(hwnd, SW_SHOW);
                        SetForegroundWindow(hwnd);
                    } else if event == WM_RBUTTONUP {
                        let menu = CreatePopupMenu();
                        if !menu.is_null() {
                            let open_txt = wide("Open Status");
                            let repair_txt = wide("Repair Desktop");
                            let exit_txt = wide("Exit");
                            AppendMenuW(menu, MF_STRING, CMD_OPEN_STATUS as usize, open_txt.as_ptr());
                            AppendMenuW(
                                menu,
                                MF_STRING,
                                CMD_REPAIR_DESKTOP as usize,
                                repair_txt.as_ptr(),
                            );
                            AppendMenuW(menu, MF_SEPARATOR, 0, null());
                            AppendMenuW(menu, MF_STRING, CMD_EXIT as usize, exit_txt.as_ptr());

                            let mut pt = POINT { x: 0, y: 0 };
                            if GetCursorPos(&mut pt) != 0 {
                                SetForegroundWindow(hwnd);
                                TrackPopupMenu(
                                    menu,
                                    TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                                    pt.x,
                                    pt.y,
                                    0,
                                    hwnd,
                                    null(),
                                );
                                PostMessageW(hwnd, WM_NULL, 0, 0);
                            }
                            DestroyMenu(menu);
                        }
                    }
                    0
                }
                WM_COMMAND => {
                    let cmd_id = (wparam & 0xffff) as u16;
                    if let Some(ctx) = ctx_ptr.as_ref() {
                        if let Ok(out) = dispatch_tray_command(cmd_id, &ctx.pipe_name, &ctx.state) {
                            let text = wide(&out.status_summary);
                            SetWindowTextW(ctx.status_label, text.as_ptr());
                            if out.show_window {
                                ShowWindow(hwnd, SW_SHOW);
                                SetForegroundWindow(hwnd);
                            }
                            if out.should_exit {
                                DestroyWindow(hwnd);
                            }
                        }
                    }
                    0
                }
                WM_TIMER => {
                    if let Some(ctx) = ctx_ptr.as_ref() {
                        let (should_exit, should_open) = ctx
                            .state
                            .lock()
                            .map(|g| {
                                (
                                    g.shutdown_requested.load(Ordering::SeqCst),
                                    g.open_console_requested.swap(false, Ordering::SeqCst),
                                )
                            })
                            .unwrap_or((false, false));
                        if should_open {
                            if let Ok(out) =
                                dispatch_tray_command(CMD_OPEN_STATUS, &ctx.pipe_name, &ctx.state)
                            {
                                let text = wide(&out.status_summary);
                                SetWindowTextW(ctx.status_label, text.as_ptr());
                            }
                            ShowWindow(hwnd, SW_SHOW);
                            SetForegroundWindow(hwnd);
                        }
                        if should_exit {
                            DestroyWindow(hwnd);
                        }
                    }
                    0
                }
                WM_CLOSE => {
                    // Closing the status window minimizes back to tray; Exit quits the Host.
                    ShowWindow(hwnd, SW_HIDE);
                    0
                }
                WM_DESTROY => {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    KillTimer(hwnd, POLL_TIMER_ID);
                    PostQuitMessage(0);
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }))
        .unwrap_or(0)
    }

    unsafe {
        let hinstance = GetModuleHandleW(null());
        let class_name = wide("PiuLinkRustHostTrayWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: LoadIconW(null_mut(), IDI_APPLICATION),
            hCursor: null_mut(),
            hbrBackground: (COLOR_WINDOW + 1) as HBRUSH,
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };
        let atom = RegisterClassExW(&wc);
        if atom == 0 {
            let err = std::io::Error::last_os_error();
            // ERROR_CLASS_ALREADY_EXISTS (1410) is benign on re-entry.
            if err.raw_os_error() != Some(1410) {
                bail!("RegisterClassExW failed: {err}");
            }
        }

        let title = wide("PiuLink Host Status");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            480,
            290,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );
        if hwnd.is_null() {
            bail!("Failed to create Host status window.");
        }

        let static_class = wide("STATIC");
        let initial_text = state
            .lock()
            .map(|g| format_host_status_summary(&g, &pipe_name))
            .unwrap_or_default();
        let initial_wide = wide(&initial_text);
        let status_label = CreateWindowExW(
            0,
            static_class.as_ptr(),
            initial_wide.as_ptr(),
            WS_CHILD | WS_VISIBLE,
            16,
            16,
            432,
            176,
            hwnd,
            null_mut(),
            hinstance,
            null(),
        );

        let btn_class = wide("BUTTON");
        for (idx, (label, cmd_id)) in [
            ("Refresh", CMD_REFRESH_STATUS),
            ("Toggle Invite", CMD_TOGGLE_INVITE),
            ("Repair Desktop", CMD_REPAIR_DESKTOP),
            ("Exit", CMD_EXIT),
        ]
        .iter()
        .enumerate()
        {
            let lbl = wide(label);
            let x = 16 + (idx as i32) * 110;
            CreateWindowExW(
                0,
                btn_class.as_ptr(),
                lbl.as_ptr(),
                WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as u32,
                x,
                204,
                102,
                32,
                hwnd,
                (*cmd_id as usize) as _,
                hinstance,
                null(),
            );
        }

        let ctx = Box::new(WindowContext {
            pipe_name,
            state,
            status_label,
        });
        let ctx_ptr = Box::into_raw(ctx);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr as isize);

        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_CALLBACK;
        nid.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
        let tip = "PiuLink Host (Pure Rust)";
        for (dst, src) in nid.szTip.iter_mut().zip(tip.encode_utf16()) {
            *dst = src;
        }
        let tray_added = Shell_NotifyIconW(NIM_ADD, &nid) != 0;
        let timer_id = SetTimer(hwnd, POLL_TIMER_ID, 250, None);
        if timer_id == 0 {
            if tray_added {
                Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DestroyWindow(hwnd);
            let _ = Box::from_raw(ctx_ptr);
            bail!("SetTimer failed: {}", std::io::Error::last_os_error());
        }

        let mut msg: MSG = std::mem::zeroed();
        loop {
            let ret = GetMessageW(&mut msg, null_mut(), 0, 0);
            if ret <= 0 {
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if tray_added {
            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = Box::from_raw(ctx_ptr);
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn run_tray_and_status_window(
    _pipe_name: String,
    _state: Arc<Mutex<HostRuntimeState>>,
) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use piulink_host_core::access_authority::DeviceAccessAuthority;
    use piulink_host_core::config::HostConfig;
    use piulink_host_core::recovery::DisplayRecoveryJournal;
    use std::sync::atomic::AtomicBool;
    use uuid::Uuid;

    #[test]
    fn tray_menu_and_status_window_buttons_all_execute_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-tray-test-{}",
            Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(HostRuntimeState::new(
            HostConfig::new(dir.clone()),
            DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap(),
            DisplayRecoveryJournal::new(dir.join("recovery.json")),
            stop.clone(),
        )));

        let open = dispatch_tray_command(CMD_OPEN_STATUS, "test.pipe", &state).unwrap();
        assert!(open.show_window);
        assert!(!open.should_exit);
        assert!(open.status_summary.contains("PiuLink Host (Pure Rust)"));

        let refresh = dispatch_tray_command(CMD_REFRESH_STATUS, "test.pipe", &state).unwrap();
        assert!(!refresh.should_exit);

        let toggle_on = dispatch_tray_command(CMD_TOGGLE_INVITE, "test.pipe", &state).unwrap();
        assert!(toggle_on.status_summary.contains("Invite: Enabled"));
        let toggle_off = dispatch_tray_command(CMD_TOGGLE_INVITE, "test.pipe", &state).unwrap();
        assert!(toggle_off.status_summary.contains("Invite: Disabled"));

        let repair = dispatch_tray_command(CMD_REPAIR_DESKTOP, "test.pipe", &state).unwrap();
        assert!(!repair.should_exit);
        assert!(!repair.message.is_empty());

        let exit = dispatch_tray_command(CMD_EXIT, "test.pipe", &state).unwrap();
        assert!(exit.should_exit);
        assert!(stop.load(Ordering::SeqCst));

        assert!(dispatch_tray_command(9999, "test.pipe", &state).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
