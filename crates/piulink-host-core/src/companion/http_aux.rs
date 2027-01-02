use super::context::CompanionContext;
use super::http::{drain_bounded_body, write_json_response};
use super::inventory::utc_rfc3339_plus_secs;
use super::types::*;
use crate::clipboard::set_clipboard_text;
use crate::file_transfer::FileTransferPairResponse;
use crate::microphone::{MicrophoneOutput, MicrophoneSlotGuard, FRAME_BYTES};
use crate::ssh::SshManager;
use base64::Engine as _;
use serde::Deserialize;
use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::net::IpAddr;
use std::sync::atomic::Ordering;

pub(super) fn handle_input_status_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    content_length: usize,
) -> std::io::Result<()> {
        if content_length > MAX_HTTP_BODY_BYTES {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }
        let parsed_val = if content_length > 0 {
            let mut buf = vec![0u8; content_length];
            reader.read_exact(&mut buf)?;
            let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf) else {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            };
            Some(val)
        } else {
            None
        };

        let action = parsed_val
            .as_ref()
            .and_then(|v| v.get("action").and_then(|a| a.as_str()))
            .unwrap_or("")
            .to_string();
        let capabilities_only = parsed_val
            .as_ref()
            .and_then(|v| v.get("capabilitiesOnly").and_then(|c| c.as_bool()))
            .unwrap_or(false);
        if let Some(val) = parsed_val {
            *ctx.last_input_status
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(val);
        }

        match action.as_str() {
            "virtualMicrophoneUse" => write_json_response(
                reader.into_inner(),
                200,
                &ctx.microphone_input_status_json(capabilities_only),
            ),
            "textFocus" => {
                let active = match ctx.text_focus_probe.as_ref() {
                    Some(probe) => probe(),
                    None => crate::input_focus::text_focus_active(),
                };
                write_json_response(
                    reader.into_inner(),
                    200,
                    &serde_json::json!({ "active": active }),
                )
            }
            "viewportCaret" | "viewportPointer" => {
                let (pointer, caret) = query_viewport_geometry();
                let point_json = |pt: Option<(f64, f64)>| match pt {
                    Some((x, y)) => serde_json::json!({ "x": x, "y": y }),
                    None => serde_json::Value::Null,
                };
                write_json_response(
                    reader.into_inner(),
                    200,
                    &serde_json::json!({
                        "pointer": point_json(pointer),
                        "caret": point_json(caret),
                    }),
                )
            }
            _ => write_json_response(
                reader.into_inner(),
                200,
                &serde_json::json!({"status": "accepted"}),
            ),
        }
}

fn normalize_screen_point(
    px: i32,
    py: i32,
    origin_x: i32,
    origin_y: i32,
    width: i32,
    height: i32,
) -> Option<(f64, f64)> {
    if width <= 0 || height <= 0 {
        return None;
    }
    let nx = ((px - origin_x) as f64 / width as f64).clamp(0.0, 1.0);
    let ny = ((py - origin_y) as f64 / height as f64).clamp(0.0, 1.0);
    Some((nx, ny))
}

// UI Automation control type constants (Windows UIAutomationClient.h)
const UIA_COMBOBOX_CONTROL_TYPE: i32 = 50003;
const UIA_EDIT_CONTROL_TYPE: i32 = 50004;
const UIA_DOCUMENT_CONTROL_TYPE: i32 = 50030;
const UIA_PANE_CONTROL_TYPE: i32 = 50033;
const UIA_WINDOW_CONTROL_TYPE: i32 = 50032;
const UIA_CUSTOM_CONTROL_TYPE: i32 = 50025;
const UIA_GROUP_CONTROL_TYPE: i32 = 50026;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct UiaFocusInfo {
    control_type: i32,
    is_enabled: Option<bool>,
    is_password: bool,
    class_name: String,
    is_value_pattern_available: bool,
    value_is_read_only: Option<bool>,
    is_text_pattern_available: bool,
    is_text_edit_pattern_available: bool,
}

fn is_known_editor_class(class_name: &str) -> bool {
    let trimmed = class_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "edit"
            | "richedit"
            | "richedit20a"
            | "richedit20w"
            | "richedit50w"
            | "richeditd2dpt"
            | "scintilla"
            | "tedit"
            | "tmemo"
            | "trichedit"
            | "textbox"
            | "_wwg"
    ) || lower.starts_with("richedit")
}

fn is_win32_editable_class(class_name: &str, style: u32) -> bool {
    const ES_READONLY: u32 = 0x0800;
    if !is_known_editor_class(class_name) {
        return false;
    }
    let lower = class_name.trim().to_ascii_lowercase();
    if lower == "edit" || lower.starts_with("richedit") {
        return (style & ES_READONLY) == 0;
    }
    true
}

fn is_uia_generic_container(control_type: i32) -> bool {
    matches!(
        control_type,
        UIA_PANE_CONTROL_TYPE
            | UIA_WINDOW_CONTROL_TYPE
            | UIA_CUSTOM_CONTROL_TYPE
            | UIA_GROUP_CONTROL_TYPE
    )
}

fn classify_uia_text_focus(info: &UiaFocusInfo) -> bool {
    if info.is_enabled == Some(false) {
        return false;
    }
    if info.is_password {
        return true;
    }
    match info.control_type {
        UIA_EDIT_CONTROL_TYPE => info.value_is_read_only != Some(true),
        UIA_DOCUMENT_CONTROL_TYPE => {
            if info.value_is_read_only == Some(true) {
                return false;
            }
            info.is_text_edit_pattern_available
                || (info.is_value_pattern_available && info.value_is_read_only == Some(false))
                || (info.is_text_pattern_available && info.value_is_read_only == Some(false))
                || is_known_editor_class(&info.class_name)
        }
        UIA_COMBOBOX_CONTROL_TYPE => {
            info.is_value_pattern_available && info.value_is_read_only == Some(false)
        }
        _ => info.is_text_edit_pattern_available && info.value_is_read_only != Some(true),
    }
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UiaFocusOutcome {
    Active,
    Inactive,
    GenericContainer,
}

#[cfg(windows)]
fn variant_as_bool(v: &windows::Win32::System::Variant::VARIANT) -> Option<bool> {
    bool::try_from(v).ok()
}

#[cfg(windows)]
fn query_uia_text_focus() -> Option<UiaFocusOutcome> {
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, UIA_IsTextEditPatternAvailablePropertyId,
        UIA_IsTextPatternAvailablePropertyId, UIA_IsValuePatternAvailablePropertyId,
        UIA_ValueIsReadOnlyPropertyId,
    };

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let need_uninit = if hr.is_ok() {
        true
    } else if hr == RPC_E_CHANGED_MODE {
        false
    } else {
        return None;
    };
    let _guard = ComGuard(need_uninit);

    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let elem = unsafe { automation.GetFocusedElement() }.ok()?;

    let control_type = unsafe { elem.CurrentControlType() }.ok()?.0;
    let is_enabled = unsafe { elem.CurrentIsEnabled() }.ok().map(|b| b.as_bool());
    let is_password = unsafe { elem.CurrentIsPassword() }
        .ok()
        .map(|b| b.as_bool())
        .unwrap_or(false);
    let class_name = unsafe { elem.CurrentClassName() }
        .ok()
        .map(|b| b.to_string())
        .unwrap_or_default();

    let is_value_pattern_available = unsafe {
        elem.GetCurrentPropertyValue(UIA_IsValuePatternAvailablePropertyId)
    }
    .ok()
    .and_then(|v| variant_as_bool(&v))
    .unwrap_or(false);

    let value_is_read_only = unsafe {
        elem.GetCurrentPropertyValue(UIA_ValueIsReadOnlyPropertyId)
    }
    .ok()
    .and_then(|v| variant_as_bool(&v));

    let is_text_pattern_available = unsafe {
        elem.GetCurrentPropertyValue(UIA_IsTextPatternAvailablePropertyId)
    }
    .ok()
    .and_then(|v| variant_as_bool(&v))
    .unwrap_or(false);

    let is_text_edit_pattern_available = unsafe {
        elem.GetCurrentPropertyValue(UIA_IsTextEditPatternAvailablePropertyId)
    }
    .ok()
    .and_then(|v| variant_as_bool(&v))
    .unwrap_or(false);

    let info = UiaFocusInfo {
        control_type,
        is_enabled,
        is_password,
        class_name,
        is_value_pattern_available,
        value_is_read_only,
        is_text_pattern_available,
        is_text_edit_pattern_available,
    };

    if classify_uia_text_focus(&info) {
        Some(UiaFocusOutcome::Active)
    } else if is_uia_generic_container(info.control_type) {
        Some(UiaFocusOutcome::GenericContainer)
    } else {
        Some(UiaFocusOutcome::Inactive)
    }
}

#[cfg(windows)]
fn query_win32_text_focus() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW,
        GetWindowThreadProcessId, GUITHREADINFO, GUI_CARETBLINKING, GWL_STYLE,
    };

    let fg = unsafe { GetForegroundWindow() };
    let tid = if !fg.is_null() {
        unsafe { GetWindowThreadProcessId(fg, std::ptr::null_mut()) }
    } else {
        0
    };

    let mut info: GUITHREADINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
    let mut ok = unsafe { GetGUIThreadInfo(tid, &mut info) };
    if ok == 0 && tid != 0 {
        ok = unsafe { GetGUIThreadInfo(0, &mut info) };
    }
    if ok != 0 && (!info.hwndCaret.is_null() || (info.flags & GUI_CARETBLINKING) != 0) {
        return true;
    }

    let target = if ok != 0 && !info.hwndFocus.is_null() {
        info.hwndFocus
    } else {
        fg
    };
    if target.is_null() {
        return false;
    }

    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(target, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return false;
    }
    let class_name = String::from_utf16_lossy(&buf[..len as usize]);
    let style = unsafe { GetWindowLongW(target, GWL_STYLE) } as u32;
    is_win32_editable_class(&class_name, style)
}

#[cfg(windows)]
fn query_text_focus_active() -> bool {
    match query_uia_text_focus() {
        Some(UiaFocusOutcome::Active) => true,
        Some(UiaFocusOutcome::Inactive) => false,
        Some(UiaFocusOutcome::GenericContainer) | None => query_win32_text_focus(),
    }
}

#[cfg(not(windows))]
fn query_text_focus_active() -> bool {
    false
}

#[cfg(windows)]
fn query_viewport_geometry() -> (Option<(f64, f64)>, Option<(f64, f64)>) {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetGUIThreadInfo, GetSystemMetrics, GUITHREADINFO, SM_CXSCREEN,
        SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };

    let (origin_x, origin_y, width, height) = unsafe {
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw > 0 && vh > 0 {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                vw,
                vh,
            )
        } else {
            (0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN))
        }
    };

    let pointer = unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut pt) != 0 {
            normalize_screen_point(pt.x, pt.y, origin_x, origin_y, width, height)
        } else {
            None
        }
    };

    let caret = unsafe {
        let mut info: GUITHREADINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(0, &mut info) != 0 && !info.hwndCaret.is_null() {
            let mut pt = POINT {
                x: (info.rcCaret.left + info.rcCaret.right) / 2,
                y: (info.rcCaret.top + info.rcCaret.bottom) / 2,
            };
            if ClientToScreen(info.hwndCaret, &mut pt) != 0 {
                normalize_screen_point(pt.x, pt.y, origin_x, origin_y, width, height)
            } else {
                None
            }
        } else {
            None
        }
    }
    .or_else(|| {
        if crate::input_focus::text_focus_active() {
            pointer
        } else {
            None
        }
    });

    (pointer, caret)
}

#[cfg(not(windows))]
fn query_viewport_geometry() -> (Option<(f64, f64)>, Option<(f64, f64)>) {
    (None, None)
}

pub(super) fn handle_displays_microphone_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    method: &str,
    mut reader: BufReader<&mut S>,
    content_length: usize,
) -> std::io::Result<()> {
        if content_length > MAX_HTTP_BODY_BYTES {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }
        if method == "POST" && content_length > 0 {
            let mut buf = vec![0u8; content_length];
            reader.read_exact(&mut buf)?;
            let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf) else {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            };
            let requested = val
                .get("selectedBackend")
                .or_else(|| val.get("backend"))
                .and_then(|v| v.as_str());
            if let Some(backend) = requested {
                if backend.is_empty() || backend == "auto" {
                    *ctx.microphone_selected_backend
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = None;
                } else {
                    let supported_backends = ctx.resolved_microphone_backends();
                    if !supported_backends.iter().any(|b| b == backend) {
                        return write_json_response(
                            reader.into_inner(),
                            400,
                            &serde_json::json!({
                                "error": "unsupported_microphone_backend",
                                "supported": !supported_backends.is_empty(),
                                "active": ctx.microphone_active.load(Ordering::Acquire),
                                "backends": supported_backends,
                                "selectedBackend": serde_json::Value::Null,
                                "accepted": false,
                            }),
                        );
                    }
                    *ctx.microphone_selected_backend
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(backend.to_string());
                }
            }
        }
        write_json_response(reader.into_inner(), 200, &ctx.microphone_capability_json())
}

fn parse_host_conf_allow_clipboard(content: &str) -> Option<bool> {
    let mut last_valid = None;
    for raw in content.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("allow_clipboard") {
            let v = val.trim().to_ascii_lowercase();
            match v.as_str() {
                "true" | "1" | "yes" | "on" => last_valid = Some(true),
                "false" | "0" | "no" | "off" => last_valid = Some(false),
                _ => {}
            }
        }
    }
    last_valid
}

fn is_host_clipboard_allowed(ctx: &CompanionContext) -> bool {
    if let Some(dir) = &ctx.identity_dir {
        let prefs_path = dir.join("host-prefs.json");
        if let Ok(bytes) = std::fs::read(&prefs_path) {
            let payload = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(payload) {
                if let Some(allowed) = val
                    .get("allowClipboard")
                    .or_else(|| val.get("allow_clipboard"))
                    .and_then(|v| v.as_bool())
                {
                    if !allowed {
                        return false;
                    }
                }
            }
        }

        let conf_path = dir.join("host.conf");
        if let Ok(content) = std::fs::read_to_string(&conf_path) {
            if let Some(false) = parse_host_conf_allow_clipboard(&content) {
                return false;
            }
        }

        if !ctx.allow_os_clipboard
            && ctx.clipboard_reader.is_none()
            && ctx.clipboard_writer.is_none()
        {
            return false;
        }
    }
    true
}

pub(super) fn handle_displays_clipboard_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    method: &str,
    mut reader: BufReader<&mut S>,
    content_length: usize,
) -> std::io::Result<()> {
        if !is_host_clipboard_allowed(ctx) {
            drain_bounded_body(&mut reader, content_length);
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({
                    "error": "clipboard_disabled",
                    "available": false,
                    "accepted": false,
                    "applied": false,
                }),
            );
        }
        if content_length > MAX_CLIPBOARD_BODY_BYTES {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_clipboard"}),
            );
        }
        let parsed_val = if method == "POST" && content_length > 0 {
            let mut buf = vec![0u8; content_length];
            reader.read_exact(&mut buf)?;
            let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf) else {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_clipboard"}),
                );
            };
            Some(val)
        } else {
            None
        };

        let incoming_text = parsed_val
            .as_ref()
            .and_then(|v| v.get("text"))
            .and_then(|t| t.as_str());
        let expected_sequence = parsed_val
            .as_ref()
            .and_then(|v| v.get("sequence"))
            .and_then(|s| s.as_u64())
            .and_then(|s| u32::try_from(s).ok());

        if let Some(text) = incoming_text {
            if !is_valid_clipboard_text(text) {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_clipboard"}),
                );
            }
        }

        // Perform potentially blocking OS clipboard reads/writes completely outside `clipboard_state` lock.
        let read_outcome = if let Some(reader) = &ctx.clipboard_reader {
            Some(reader())
        } else if ctx.allow_os_clipboard {
            Some(read_os_clipboard_with_privacy_check())
        } else {
            None
        };

        let os_files = if ctx.allow_os_clipboard && ctx.clipboard_reader.is_none() {
            let raw = read_os_clipboard_files();
            if raw.is_empty() {
                Vec::new()
            } else {
                super::http_files::authorize_clipboard_files(ctx, &raw)
            }
        } else {
            Vec::new()
        };

        let mut available = true;
        let mut privacy_blocked = false;
        let _current_seq = {
            let mut state = ctx
                .clipboard_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(read_res) = read_outcome {
                match read_res {
                    Ok(ClipboardReadOutcome::PrivacyBlocked) => {
                        privacy_blocked = true;
                    }
                    Ok(ClipboardReadOutcome::Text(os_text)) => {
                        let filtered = os_text.filter(|t| is_valid_clipboard_text(t));
                        let text_changed = filtered != state.text;
                        let files_changed =
                            ctx.allow_os_clipboard && ctx.clipboard_reader.is_none() && os_files != state.files;
                        if text_changed || files_changed {
                            state.text = filtered;
                            if ctx.allow_os_clipboard && ctx.clipboard_reader.is_none() {
                                state.files = os_files;
                            }
                            state.sequence = state.sequence.saturating_add(1).max(1);
                            state.updated_at = utc_rfc3339_plus_secs(0);
                        }
                    }
                    Err(_) => {
                        if !os_files.is_empty() {
                            if os_files != state.files {
                                state.files = os_files;
                                state.sequence = state.sequence.saturating_add(1).max(1);
                                state.updated_at = utc_rfc3339_plus_secs(0);
                            }
                        } else {
                            available = false;
                        }
                    }
                }
            }
            state.sequence
        };

        if let Some(text) = incoming_text {
            // Serialize clipboard writes under `clipboard_write_lock` while checking and updating
            // `clipboard_state` cleanly around the OS/custom write so stale concurrent callers
            // return `applied: false` without touching the OS clipboard.
            let _write_guard = ctx
                .clipboard_write_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let live_seq = {
                let mut state = ctx
                    .clipboard_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(reader) = &ctx.clipboard_reader {
                    if let Ok(ClipboardReadOutcome::Text(os_text)) = reader() {
                        let filtered = os_text.filter(|t| is_valid_clipboard_text(t));
                        if filtered != state.text {
                            state.text = filtered;
                            state.sequence = state.sequence.saturating_add(1).max(1);
                            state.updated_at = utc_rfc3339_plus_secs(0);
                        }
                    }
                }
                state.sequence
            };
            let sequence_matches =
                expected_sequence.is_none_or(|expected| expected == live_seq);
            if sequence_matches {
                let write_res = if let Some(writer) = &ctx.clipboard_writer {
                    writer(text)
                } else if ctx.allow_os_clipboard {
                    set_clipboard_text(text)
                } else {
                    Ok(())
                };
                if let Err(err) = write_res {
                    return write_json_response(
                        reader.into_inner(),
                        503,
                        &serde_json::json!({
                            "error": "clipboard_unavailable",
                            "detail": err.to_string(),
                            "available": false,
                            "applied": false,
                            "accepted": false,
                            "sequence": live_seq,
                            "updatedAt": ctx.clipboard_state.lock().unwrap_or_else(|e| e.into_inner()).updated_at,
                        }),
                    );
                }
                let mut state = ctx
                    .clipboard_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if expected_sequence.is_none_or(|expected| expected == state.sequence) {
                    state.text = Some(text.to_string());
                    state.sequence = state.sequence.saturating_add(1).max(1);
                    state.updated_at = utc_rfc3339_plus_secs(0);
                    return write_json_response(
                        reader.into_inner(),
                        200,
                        &serde_json::json!({
                            "status": "accepted",
                            "accepted": true,
                            "available": true,
                            "applied": true,
                            "privacyBlocked": false,
                            "sequence": state.sequence,
                            "text": serde_json::Value::Null,
                            "updatedAt": state.updated_at,
                        }),
                    );
                }
            }
        }

        let state = ctx
            .clipboard_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let response_text = if privacy_blocked {
            None
        } else {
            state.text.as_deref()
        };
        let response_files: &[ClipboardFileEntry] = if privacy_blocked {
            &[]
        } else {
            &state.files
        };
        write_json_response(
            reader.into_inner(),
            200,
            &serde_json::json!({
                "status": "accepted",
                "accepted": true,
                "available": available,
                "applied": false,
                "privacyBlocked": privacy_blocked,
                "sequence": state.sequence,
                "text": response_text,
                "files": response_files,
                "updatedAt": state.updated_at,
            }),
        )
}

pub(super) fn handle_displays_drag_out_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    content_length: usize,
    paired_tls: bool,
    peer_fp: Option<&str>,
) -> std::io::Result<()> {
    if !paired_tls {
        drain_bounded_body(&mut reader, content_length);
        return write_json_response(
            reader.into_inner(),
            403,
            &serde_json::json!({"error": "paired_tls_required"}),
        );
    }
    if !is_host_clipboard_allowed(ctx) {
        drain_bounded_body(&mut reader, content_length);
        return write_json_response(
            reader.into_inner(), 403, &serde_json::json!({"error": "clipboard_disabled"}),
        );
    }
    if !super::http_files::is_permanently_trusted_peer(ctx, peer_fp) {
        drain_bounded_body(&mut reader, content_length);
        return write_json_response(
            reader.into_inner(),
            403,
            &serde_json::json!({"error": "permanent_trust_required"}),
        );
    }
    if content_length > 0 && content_length <= MAX_HTTP_BODY_BYTES {
        let mut discard = vec![0u8; content_length];
        let _ = reader.read_exact(&mut discard);
    }
    let files = if ctx.allow_os_clipboard {
        trigger_remote_drag_out_copy();
        let mut collected = Vec::new();
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(30));
            let raw = read_os_clipboard_files();
            if !raw.is_empty() {
                collected = super::http_files::authorize_clipboard_files(ctx, &raw);
                if !collected.is_empty() {
                    break;
                }
            }
        }
        collected
    } else {
        Vec::new()
    };
    write_json_response(
        reader.into_inner(),
        200,
        &serde_json::json!({
            "files": files,
        }),
    )
}

pub(super) fn handle_microphone_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    paired_tls: bool,
    headers: &HashMap<String, String>,
) -> std::io::Result<()> {
        if !paired_tls {
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "paired_tls_required"}),
            );
        }
        let session_id = headers
            .get("x-piulink-session")
            .and_then(|v| uuid::Uuid::parse_str(v).ok());
        let upgrade_ok = headers
            .get("upgrade")
            .is_some_and(|v| v == "piulink-microphone-v1")
            && headers
                .get("connection")
                .is_some_and(|v| v.split(',').any(|p| p.trim().eq_ignore_ascii_case("upgrade")))
            && session_id.is_some();
        if !upgrade_ok {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_microphone_request"}),
            );
        }
        let requested_backend = headers
            .get("x-piulink-microphone-backend")
            .map(|v| v.trim())
            .filter(|v| !v.is_empty());
        if let Some(backend) = requested_backend {
            if backend != "usbip" && backend != "wasapi" {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "unsupported_microphone_backend"}),
                );
            }
        }
        let Some(_slot) = MicrophoneSlotGuard::try_acquire(&ctx.microphone_active) else {
            return write_json_response(
                reader.into_inner(),
                409,
                &serde_json::json!({"error": "microphone_busy"}),
            );
        };
        let preferred_backend = requested_backend.map(str::to_string).or_else(|| {
            ctx.microphone_selected_backend
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
        });
        let mut output = match MicrophoneOutput::open(preferred_backend.as_deref()) {
            Ok(out) => out,
            Err(err) => {
                eprintln!("[piulink-host] virtual microphone open failed: {err}");
                return write_json_response(
                    reader.into_inner(),
                    503,
                    &serde_json::json!({
                        "error": "virtual_microphone_unavailable",
                        "detail": err.to_string(),
                    }),
                );
            }
        };
        let active_backend = output.backend();
        *ctx.microphone_active_backend
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(active_backend.to_string());
        *ctx.microphone_active_usb_probe
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = output.usb_in_use_probe();

        struct ActiveMicCleanup<'a>(&'a CompanionContext);
        impl Drop for ActiveMicCleanup<'_> {
            fn drop(&mut self) {
                *self
                    .0
                    .microphone_active_backend
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
                *self
                    .0
                    .microphone_active_usb_probe
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
        let _cleanup = ActiveMicCleanup(ctx);

        let encoded_name = base64::engine::general_purpose::STANDARD
            .encode(output.recording_device_name().as_bytes());
        let upgrade_resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Connection: Upgrade\r\n\
             Upgrade: piulink-microphone-v1\r\n\
             X-PiuLink-Microphone-Backend: {active_backend}\r\n\
             X-PiuLink-Input: {encoded_name}\r\n\r\n"
        );
        if reader.get_mut().write_all(upgrade_resp.as_bytes()).is_err()
            || reader.get_mut().flush().is_err()
        {
            return Ok(());
        }
        let _ = reader.get_mut().set_microphone_streaming_mode();
        const MIC_STREAM_IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
        let mut frames_until_ack: u8 = 1;
        stream_microphone_frames(
            &mut reader,
            MIC_STREAM_IDLE_TIMEOUT,
            |reader: &mut BufReader<&mut S>, frame| {
            if let Err(err) = output.write_frame(frame) {
                eprintln!("[piulink-host] virtual microphone write failed: {err}");
                return false;
            }
            frames_until_ack -= 1;
            if frames_until_ack == 0 {
                if reader.get_mut().write_all(&[1u8]).is_err()
                    || reader.get_mut().flush().is_err()
                {
                    return false;
                }
                frames_until_ack = 5;
            }
            true
        });
        Ok(())
}

fn stream_microphone_frames<R, F>(
    reader: &mut R,
    idle_timeout: std::time::Duration,
    mut on_frame: F,
) where
    R: Read,
    F: FnMut(&mut R, &[u8; FRAME_BYTES]) -> bool,
{
    let mut frame = [0u8; FRAME_BYTES];
    let mut last_audio_at = std::time::Instant::now();
    loop {
        let mut offset = 0usize;
        let mut frame_ok = true;
        while offset < frame.len() {
            match reader.read(&mut frame[offset..]) {
                Ok(0) => {
                    frame_ok = false;
                    break;
                }
                Ok(n) => {
                    offset += n;
                    if offset < frame.len() && last_audio_at.elapsed() >= idle_timeout {
                        eprintln!(
                            "[piulink-host] releasing idle remote microphone slot after {}s without a full audio frame",
                            idle_timeout.as_secs()
                        );
                        frame_ok = false;
                        break;
                    }
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    if last_audio_at.elapsed() >= idle_timeout {
                        eprintln!(
                            "[piulink-host] releasing idle remote microphone slot after {}s without audio",
                            idle_timeout.as_secs()
                        );
                        frame_ok = false;
                        break;
                    }
                }
                Err(_) => {
                    frame_ok = false;
                    break;
                }
            }
        }
        if !frame_ok {
            break;
        }
        last_audio_at = std::time::Instant::now();
        if !on_frame(reader, &frame) {
            break;
        }
    }
}

#[cfg(test)]
fn is_loopback_host_header(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return false;
    }
    let bare = if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else {
            return false;
        };
        if !after.is_empty()
            && !after
                .strip_prefix(':')
                .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        {
            return false;
        }
        addr
    } else if let Some((h, p)) = trimmed.rsplit_once(':') {
        if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) {
            h
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    bare.eq_ignore_ascii_case("localhost") || bare == "127.0.0.1" || bare == "::1"
}

#[cfg(test)]
fn is_allowed_loopback_caller(
    peer_ip: IpAddr,
    headers: &HashMap<String, String>,
) -> bool {
    if !canonical_peer_ip(peer_ip).is_loopback() {
        return false;
    }
    if let Some(host) = headers.get("host") {
        if !is_loopback_host_header(host) {
            return false;
        }
    }
    if headers.contains_key("origin") || headers.contains_key("referer") {
        return false;
    }
    if let Some(site) = headers.get("sec-fetch-site") {
        if !site.trim().eq_ignore_ascii_case("none") {
            return false;
        }
    }
    true
}

pub(super) fn handle_ssh_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    reader: BufReader<&mut S>,
    paired_tls: bool,
    _peer_ip: IpAddr,
    _headers: &HashMap<String, String>,
) -> std::io::Result<()> {
        // Never allow unauthenticated loopback access: P2P direct-invite tunnels
        // forward remote TCP 48011 streams to 127.0.0.1:48011.
        if !paired_tls {
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "paired_tls_required"}),
            );
        }
        let port = ctx
            .ssh
            .as_ref()
            .map(SshManager::configured_port)
            .unwrap_or(22);
        let username = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "user".to_string());
        write_json_response(
            reader.into_inner(),
            200,
            &serde_json::json!({"username": username, "port": port, "platform": std::env::consts::OS}),
        )
}

pub(super) fn handle_ssh_authorize_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    content_length: usize,
    paired_tls: bool,
    peer_fp: Option<&str>,
    _peer_ip: IpAddr,
    _headers: &HashMap<String, String>,
) -> std::io::Result<()> {
        // Never allow unauthenticated loopback access: P2P direct-invite tunnels
        // forward remote TCP 48011 streams to 127.0.0.1:48011.
        if !paired_tls {
            drain_bounded_body(&mut reader, content_length);
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "paired_tls_required"}),
            );
        }
        if !super::http_files::is_permanently_trusted_peer(ctx, peer_fp) {
            drain_bounded_body(&mut reader, content_length);
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "permanent_trust_required"}),
            );
        }
        if content_length < 16 || content_length > 4096 {
            drain_bounded_body(&mut reader, content_length);
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }
        let mut buf = vec![0u8; content_length];
        reader.read_exact(&mut buf)?;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct SshAuthReq {
            public_key: String,
            device_name: String,
        }
        let Ok(req) = serde_json::from_slice::<SshAuthReq>(&buf) else {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        };
        let trimmed_name = req.device_name.trim();
        if trimmed_name.is_empty()
            || trimmed_name.len() > 80
            || trimmed_name.chars().any(char::is_control)
        {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }
        let Some(ssh_mgr) = &ctx.ssh else {
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "authorization_unavailable"}),
            );
        };
        let fp = peer_fp.unwrap_or_default();
        let result = ssh_mgr.authorize_device_key(fp, &req.public_key);
        // Revocation may have raced the request while its body was being read.
        if result.is_ok() && !super::http_files::is_permanently_trusted_peer(ctx, Some(fp)) {
            let _ = ssh_mgr.revoke_device_keys(fp);
            return write_json_response(
                reader.into_inner(), 403, &serde_json::json!({"error": "permanent_trust_required"}),
            );
        }
        match result {
            Ok(_) => {
                let username = std::env::var("USERNAME")
                    .or_else(|_| std::env::var("USER"))
                    .unwrap_or_else(|_| "user".to_string());
                write_json_response(
                    reader.into_inner(),
                    200,
                    &serde_json::json!({
                        "status": "authorized",
                        "username": username,
                        "port": ssh_mgr.configured_port(),
                        "platform": std::env::consts::OS
                    }),
                )
            }
            Err(err) => {
                if err.downcast_ref::<std::io::Error>().is_some() {
                    write_json_response(
                        reader.into_inner(),
                        500,
                        &serde_json::json!({
                            "error": "ssh_authorization_failed",
                            "detail": err.to_string(),
                        }),
                    )
                } else {
                    write_json_response(
                        reader.into_inner(),
                        400,
                        &serde_json::json!({"error": "invalid_request"}),
                    )
                }
            }
        }
}

pub(super) fn handle_transfer_pair_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    content_length: usize,
    paired_tls: bool,
    peer_ip: IpAddr,
    peer_fp: Option<&str>,
) -> std::io::Result<()> {
        if !paired_tls {
            drain_bounded_body(&mut reader, content_length);
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "pairing_unavailable"}),
            );
        }
        if !super::http_files::is_permanently_trusted_peer(ctx, peer_fp) {
            drain_bounded_body(&mut reader, content_length);
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "permanent_trust_required"}),
            );
        }
        if content_length < 20 || content_length > 4096 {
            drain_bounded_body(&mut reader, content_length);
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }
        let mut buf = vec![0u8; content_length];
        reader.read_exact(&mut buf)?;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PairReq {
            transport: Option<String>,
            device_id: String,
            device_name: String,
            #[serde(default)]
            receiver_port: Option<i32>,
        }
        let Ok(req) = serde_json::from_slice::<PairReq>(&buf) else {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        };
        if req.transport.as_deref() != Some("tls-v2") {
            return write_json_response(
                reader.into_inner(),
                409,
                &serde_json::json!({"error": "transfer_update_required"}),
            );
        }
        let name = req.device_name.trim();
        let device_id = req.device_id.trim();
        let valid_device_id = (8..=128).contains(&device_id.len())
            && device_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
        if !valid_device_id
            || name.is_empty()
            || name.len() > 80
            || name.chars().any(char::is_control)
            || req.receiver_port.is_some_and(|p| !(1..=65535).contains(&p))
        {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request"}),
            );
        }
        let Some(ft) = &ctx.file_transfer else {
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "pairing_unavailable"}),
            );
        };
        match ft.load_or_create() {
            Ok(cfg) => {
                let peer_ip_str = canonical_peer_ip(peer_ip).to_string();
                let requested_port = req.receiver_port.map(|p| p as u16);
                let (final_cfg, effective_port) = if let Some(fp) = peer_fp {
                    match ft.register_paired_peer(
                        req.device_id.trim().to_string(),
                        name.to_string(),
                        peer_ip_str,
                        requested_port,
                        fp.to_string(),
                        cfg.token.clone(),
                    ) {
                        Ok(res) => res,
                        Err(err) => {
                            return write_json_response(
                                reader.into_inner(),
                                503,
                                &serde_json::json!({
                                    "error": "pairing_failed",
                                    "detail": err.to_string(),
                                }),
                            );
                        }
                    }
                } else {
                    (cfg, requested_port)
                };
                let response = FileTransferPairResponse::ready(
                    &final_cfg,
                    ctx.host_fingerprint.clone(),
                    effective_port,
                );
                let response_json = serde_json::to_value(&response).unwrap_or_default();
                write_json_response(reader.into_inner(), 200, &response_json)
            }
            Err(err) => write_json_response(
                reader.into_inner(),
                503,
                &serde_json::json!({
                    "error": "pairing_failed",
                    "detail": err.to_string(),
                }),
            ),
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_transfer::FileTransferManager;
    use std::io::Cursor;
    use std::net::{Ipv4Addr, Ipv6Addr};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    struct MockStream {
        reader: Cursor<Vec<u8>>,
        written: Vec<u8>,
    }

    impl MockStream {
        fn new(body: &[u8]) -> Self {
            Self {
                reader: Cursor::new(body.to_vec()),
                written: Vec::new(),
            }
        }

        fn parse_response(&self) -> (u16, serde_json::Value) {
            let text = String::from_utf8_lossy(&self.written);
            let (head, body) = text
                .split_once("\r\n\r\n")
                .expect("HTTP response should contain header/body separator");
            let status: u16 = head
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|s| s.parse().ok())
                .expect("HTTP status line should contain numeric status");
            let json = serde_json::from_str(body).expect("response body should be valid JSON");
            (status, json)
        }
    }

    impl Read for MockStream {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.reader.read(buf)
        }
    }

    impl Write for MockStream {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl TerminalHttpStream for MockStream {
        fn set_terminal_streaming_mode(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, AtomicOrdering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "piulink-http-aux-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn loopback_host_header_accepts_only_loopback_hosts() {
        for valid in [
            "localhost",
            "LOCALHOST",
            "localhost:48011",
            "127.0.0.1",
            "127.0.0.1:48011",
            "[::1]",
            "[::1]:48011",
            " 127.0.0.1:8080 ",
        ] {
            assert!(is_loopback_host_header(valid), "expected valid: {valid:?}");
        }
        for invalid in [
            "",
            "   ",
            "evil.example",
            "evil.example:48011",
            "localhost.evil.com",
            "127.0.0.1.evil.com",
            "[::1",
            "[::1]extra",
            "[::1]:abc",
            "127.0.0.1:abc",
            "127.0.0.2",
            "0.0.0.0",
        ] {
            assert!(
                !is_loopback_host_header(invalid),
                "expected invalid: {invalid:?}"
            );
        }
    }

    #[test]
    fn allowed_loopback_caller_blocks_browser_csrf_and_rebinding() {
        let lo_v4 = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let lo_v6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
        let mapped_lo = IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped());
        let lan_ip = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10));

        // Valid loopback CLI callers without Origin/Referer.
        let mut h_cli = HashMap::new();
        assert!(is_allowed_loopback_caller(lo_v4, &h_cli));
        assert!(is_allowed_loopback_caller(lo_v6, &h_cli));
        assert!(is_allowed_loopback_caller(mapped_lo, &h_cli));
        h_cli.insert("host".to_string(), "127.0.0.1:48011".to_string());
        assert!(is_allowed_loopback_caller(lo_v4, &h_cli));

        // Allow Sec-Fetch-Site: none (case-insensitive, trimmed).
        let mut h_none = h_cli.clone();
        h_none.insert("sec-fetch-site".to_string(), " None ".to_string());
        assert!(is_allowed_loopback_caller(lo_v4, &h_none));

        // Block non-loopback peer IP.
        assert!(!is_allowed_loopback_caller(lan_ip, &h_cli));

        // Block DNS-rebinding Host header.
        let mut h_rebind = HashMap::new();
        h_rebind.insert("host".to_string(), "attacker.example:48011".to_string());
        assert!(!is_allowed_loopback_caller(lo_v4, &h_rebind));

        // Block Origin header.
        let mut h_origin = h_cli.clone();
        h_origin.insert("origin".to_string(), "http://attacker.example".to_string());
        assert!(!is_allowed_loopback_caller(lo_v4, &h_origin));

        // Block Referer header.
        let mut h_referer = h_cli.clone();
        h_referer.insert(
            "referer".to_string(),
            "http://attacker.example/page".to_string(),
        );
        assert!(!is_allowed_loopback_caller(lo_v4, &h_referer));

        // Block Sec-Fetch-Site: cross-site (and same-site / same-origin).
        for site in ["cross-site", "same-site", "same-origin"] {
            let mut h_site = h_cli.clone();
            h_site.insert("sec-fetch-site".to_string(), site.to_string());
            assert!(
                !is_allowed_loopback_caller(lo_v4, &h_site),
                "expected blocked Sec-Fetch-Site: {site}"
            );
        }
    }

    #[test]
    fn transfer_pair_validates_device_id_length_and_charset() {
        let dir = temp_dir("pair-device-id");
        let ft = FileTransferManager::new(dir.join("file-transfer.json"), dir.join("staging"));
        let peer_fp = "BB".repeat(32);
        let mut auth = crate::access_authority::DeviceAccessAuthority::open(
            dir.join("device-access.json"),
        )
        .unwrap();
        auth.register_device(&peer_fp, "Test Phone", true).unwrap();
        let mut ctx = CompanionContext::new("AA".repeat(32))
            .with_authority(std::sync::Arc::new(std::sync::Mutex::new(auth)));
        ctx.file_transfer = Some(ft);
        let peer_ip = IpAddr::V4(Ipv4Addr::LOCALHOST);

        let send = |device_id: &str| -> (u16, serde_json::Value) {
            let body = serde_json::to_vec(&serde_json::json!({
                "transport": "tls-v2",
                "deviceId": device_id,
                "deviceName": "Test Phone",
            }))
            .unwrap();
            let mut stream = MockStream::new(&body);
            let reader = BufReader::new(&mut stream);
            handle_transfer_pair_route(
                &ctx,
                reader,
                body.len(),
                true,
                peer_ip,
                Some(&peer_fp),
            )
            .unwrap();
            stream.parse_response()
        };

        // Boundary lengths: 7 rejected, 8 accepted, 128 accepted, 129 rejected.
        let id7 = "a".repeat(7);
        let id8 = "a".repeat(8);
        let id128 = "b".repeat(128);
        let id129 = "b".repeat(129);

        let (s7, j7) = send(&id7);
        assert_eq!(s7, 400, "length 7 should fail: {j7}");
        assert_eq!(j7["error"], "invalid_request");

        let (s8, j8) = send(&id8);
        assert_eq!(s8, 200, "length 8 should pass: {j8}");
        assert_eq!(j8["status"], "ready");

        let (s128, j128) = send(&id128);
        assert_eq!(s128, 200, "length 128 should pass: {j128}");
        assert_eq!(j128["status"], "ready");

        let (s129, j129) = send(&id129);
        assert_eq!(s129, 400, "length 129 should fail: {j129}");
        assert_eq!(j129["error"], "invalid_request");

        // Invalid charsets rejected.
        for bad in ["device id", "device.id", "device/id", "device:id", "设备id1234"] {
            let (status, json) = send(bad);
            assert_eq!(status, 400, "expected invalid charset for {bad:?}: {json}");
            assert_eq!(json["error"], "invalid_request");
        }

        // Valid charset (alphanumeric, '-', '_') accepted.
        let (status, json) = send("Dev_09-azAZ");
        assert_eq!(status, 200, "expected valid charset to pass: {json}");
        assert_eq!(json["status"], "ready");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn allow_once_guest_rejected_from_ssh_authorize_and_transfer_pair() {
        let dir = temp_dir("allow-once-reject");
        let ft = FileTransferManager::new(dir.join("file-transfer.json"), dir.join("staging"));
        let guest_fp = "CC".repeat(32);
        let mut auth = crate::access_authority::DeviceAccessAuthority::open(
            dir.join("device-access.json"),
        )
        .unwrap();
        auth.register_device(&guest_fp, "Guest Phone", false).unwrap();
        let mut ctx = CompanionContext::new("AA".repeat(32))
            .with_authority(std::sync::Arc::new(std::sync::Mutex::new(auth)));
        ctx.file_transfer = Some(ft);
        ctx.ssh = Some(SshManager::new(
            dir.join("authorized_keys"),
            dir.join("sshd_config"),
        ));
        let peer_ip = IpAddr::V4(Ipv4Addr::LOCALHOST);

        let ssh_body = serde_json::to_vec(&serde_json::json!({
            "publicKey": "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901== guest@phone",
            "deviceName": "Guest Phone",
        }))
        .unwrap();
        let mut stream1 = MockStream::new(&ssh_body);
        handle_ssh_authorize_route(
            &ctx,
            BufReader::new(&mut stream1),
            ssh_body.len(),
            true,
            Some(&guest_fp),
            peer_ip,
            &HashMap::new(),
        )
        .unwrap();
        let (s1, j1) = stream1.parse_response();
        assert_eq!(s1, 403, "AllowOnce guest must not authorize SSH: {j1}");
        assert_eq!(j1["error"], "permanent_trust_required");

        let pair_body = serde_json::to_vec(&serde_json::json!({
            "transport": "tls-v2",
            "deviceId": "GuestDevice123",
            "deviceName": "Guest Phone",
        }))
        .unwrap();
        let mut stream2 = MockStream::new(&pair_body);
        handle_transfer_pair_route(
            &ctx,
            BufReader::new(&mut stream2),
            pair_body.len(),
            true,
            peer_ip,
            Some(&guest_fp),
        )
        .unwrap();
        let (s2, j2) = stream2.parse_response();
        assert_eq!(s2, 403, "AllowOnce guest must not pair file transfer: {j2}");
        assert_eq!(j2["error"], "permanent_trust_required");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn microphone_route_accepts_comma_separated_connection_upgrade() {
        let ctx = CompanionContext::new("test-fingerprint");
        ctx.microphone_active.store(true, Ordering::SeqCst);

        let mut headers = HashMap::new();
        headers.insert("upgrade".to_string(), "piulink-microphone-v1".to_string());
        headers.insert("connection".to_string(), "keep-alive, Upgrade".to_string());
        headers.insert(
            "x-piulink-session".to_string(),
            uuid::Uuid::new_v4().to_string(),
        );

        let mut stream = MockStream::new(b"");
        handle_microphone_route(&ctx, BufReader::new(&mut stream), true, &headers).unwrap();
        let (status, json) = stream.parse_response();
        assert_eq!(status, 409, "expected upgrade header check to pass and hit busy slot: {json}");
        assert_eq!(json["error"], "microphone_busy");

        // Missing upgrade token should still be rejected with 400.
        headers.insert("connection".to_string(), "keep-alive".to_string());
        let mut stream2 = MockStream::new(b"");
        handle_microphone_route(&ctx, BufReader::new(&mut stream2), true, &headers).unwrap();
        let (status2, json2) = stream2.parse_response();
        assert_eq!(status2, 400);
        assert_eq!(json2["error"], "invalid_microphone_request");
    }

    #[test]
    fn normalize_screen_point_clamps_and_handles_virtual_origin() {
        assert_eq!(normalize_screen_point(960, 540, 0, 0, 1920, 1080), Some((0.5, 0.5)));
        assert_eq!(normalize_screen_point(-960, 540, -1920, 0, 3840, 1080), Some((0.25, 0.5)));
        assert_eq!(normalize_screen_point(-50, 2000, 0, 0, 1920, 1080), Some((0.0, 1.0)));
        assert_eq!(normalize_screen_point(10, 10, 0, 0, 0, 1080), None);
    }

    #[test]
    fn classify_uia_text_focus_distinguishes_editable_and_readonly_controls() {
        // Editable Edit control (Win32 Edit / Chrome input / WPF TextBox)
        assert!(classify_uia_text_focus(&UiaFocusInfo {
            control_type: UIA_EDIT_CONTROL_TYPE,
            is_enabled: Some(true),
            value_is_read_only: Some(false),
            ..Default::default()
        }));
        // Read-only Edit control must not trigger keyboard
        assert!(!classify_uia_text_focus(&UiaFocusInfo {
            control_type: UIA_EDIT_CONTROL_TYPE,
            is_enabled: Some(true),
            value_is_read_only: Some(true),
            ..Default::default()
        }));
        // Disabled Edit control must not trigger keyboard
        assert!(!classify_uia_text_focus(&UiaFocusInfo {
            control_type: UIA_EDIT_CONTROL_TYPE,
            is_enabled: Some(false),
            ..Default::default()
        }));
        // Password box triggers keyboard
        assert!(classify_uia_text_focus(&UiaFocusInfo {
            control_type: UIA_CUSTOM_CONTROL_TYPE,
            is_enabled: Some(true),
            is_password: true,
            ..Default::default()
        }));
        // Read-only browser Document (plain webpage) must not trigger keyboard
        assert!(!classify_uia_text_focus(&UiaFocusInfo {
            control_type: UIA_DOCUMENT_CONTROL_TYPE,
            is_enabled: Some(true),
            is_text_pattern_available: true,
            value_is_read_only: Some(true),
            ..Default::default()
        }));
        // Editable Document (contenteditable / modern Notepad / Word) triggers keyboard
        assert!(classify_uia_text_focus(&UiaFocusInfo {
            control_type: UIA_DOCUMENT_CONTROL_TYPE,
            is_enabled: Some(true),
            is_text_edit_pattern_available: true,
            ..Default::default()
        }));
        assert!(classify_uia_text_focus(&UiaFocusInfo {
            control_type: UIA_DOCUMENT_CONTROL_TYPE,
            is_enabled: Some(true),
            class_name: "RichEditD2DPT".into(),
            ..Default::default()
        }));
        // Editable vs read-only ComboBox
        assert!(classify_uia_text_focus(&UiaFocusInfo {
            control_type: UIA_COMBOBOX_CONTROL_TYPE,
            is_enabled: Some(true),
            is_value_pattern_available: true,
            value_is_read_only: Some(false),
            ..Default::default()
        }));
        assert!(!classify_uia_text_focus(&UiaFocusInfo {
            control_type: UIA_COMBOBOX_CONTROL_TYPE,
            is_enabled: Some(true),
            is_value_pattern_available: true,
            value_is_read_only: Some(true),
            ..Default::default()
        }));
    }

    #[test]
    fn win32_editable_class_checks_known_editors_and_readonly_style() {
        assert!(is_win32_editable_class("Edit", 0));
        assert!(!is_win32_editable_class("Edit", 0x0800));
        assert!(is_win32_editable_class("RICHEDIT50W", 0));
        assert!(!is_win32_editable_class("RICHEDIT50W", 0x0800));
        assert!(is_win32_editable_class("Scintilla", 0));
        assert!(!is_win32_editable_class("Chrome_WidgetWin_1", 0));
        assert!(!is_win32_editable_class("Button", 0));
    }

    #[test]
    fn microphone_partial_byte_trickle_cannot_reset_idle_timeout() {
        struct TrickleReader {
            step_delay: std::time::Duration,
            reads: usize,
        }
        impl Read for TrickleReader {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                std::thread::sleep(self.step_delay);
                self.reads += 1;
                if !buf.is_empty() {
                    buf[0] = 0x5A;
                    Ok(1)
                } else {
                    Ok(0)
                }
            }
        }

        let mut reader = TrickleReader {
            step_delay: std::time::Duration::from_millis(15),
            reads: 0,
        };
        let mut completed_frames = 0usize;
        let started = std::time::Instant::now();
        stream_microphone_frames(&mut reader, std::time::Duration::from_millis(60), |_, _| {
            completed_frames += 1;
            true
        });
        let elapsed = started.elapsed();
        assert_eq!(completed_frames, 0, "1-byte trickle must not complete a frame");
        assert!(
            reader.reads >= 4 && elapsed < std::time::Duration::from_secs(1),
            "1-byte trickle should expire near idle_timeout instead of resetting deadline (reads={}, elapsed={elapsed:?})",
            reader.reads
        );

        let full_payload = vec![0x2Au8; crate::microphone::FRAME_BYTES * 2 + 10];
        let mut cursor = std::io::Cursor::new(full_payload);
        let mut emitted = 0usize;
        stream_microphone_frames(&mut cursor, std::time::Duration::from_millis(200), |_, _| {
            emitted += 1;
            true
        });
        assert_eq!(emitted, 2);
    }

    #[test]
    fn clipboard_route_enforces_host_allow_clipboard_setting() {
        let dir = temp_dir("allow-clipboard");

        // 1. host-prefs.json allowClipboard: false -> 403 on both GET and POST.
        std::fs::write(
            dir.join("host-prefs.json"),
            r#"{"allowClipboard": false}"#,
        )
        .unwrap();
        let ctx_prefs_off = CompanionContext::new("AA".repeat(32))
            .with_identity_dir(dir.clone())
            .with_os_clipboard(true);

        let mut drag = MockStream::new(&[]);
        handle_displays_drag_out_route(&ctx_prefs_off, BufReader::new(&mut drag), 0, true, None).unwrap();
        let (status, payload) = drag.parse_response();
        assert_eq!(status, 403);
        assert_eq!(payload["error"], "clipboard_disabled");

        let mut get_stream = MockStream::new(&[]);
        handle_displays_clipboard_route(
            &ctx_prefs_off,
            "GET",
            BufReader::new(&mut get_stream),
            0,
        )
        .unwrap();
        let (st, json) = get_stream.parse_response();
        assert_eq!(st, 403);
        assert_eq!(json["error"], "clipboard_disabled");
        assert_eq!(json["available"], false);

        let post_body = br#"{"sessionId":"s1","sequence":1,"text":"secret"}"#;
        let mut post_stream = MockStream::new(post_body);
        handle_displays_clipboard_route(
            &ctx_prefs_off,
            "POST",
            BufReader::new(&mut post_stream),
            post_body.len(),
        )
        .unwrap();
        let (st, json) = post_stream.parse_response();
        assert_eq!(st, 403);
        assert_eq!(json["error"], "clipboard_disabled");
        assert_eq!(json["applied"], false);

        // 2. host.conf allow_clipboard = false -> 403 on both GET and POST.
        let _ = std::fs::remove_file(dir.join("host-prefs.json"));
        std::fs::write(dir.join("host.conf"), "allow_clipboard = false\n").unwrap();
        let ctx_conf_off = CompanionContext::new("AA".repeat(32))
            .with_identity_dir(dir.clone())
            .with_os_clipboard(true);
        let mut get_stream2 = MockStream::new(&[]);
        handle_displays_clipboard_route(
            &ctx_conf_off,
            "GET",
            BufReader::new(&mut get_stream2),
            0,
        )
        .unwrap();
        let (st2, json2) = get_stream2.parse_response();
        assert_eq!(st2, 403);
        assert_eq!(json2["error"], "clipboard_disabled");

        // 3. identity_dir set + with_os_clipboard(false) (no custom test hooks) -> 403.
        let _ = std::fs::remove_file(dir.join("host.conf"));
        let ctx_os_off = CompanionContext::new("AA".repeat(32))
            .with_identity_dir(dir.clone())
            .with_os_clipboard(false);
        let mut get_stream3 = MockStream::new(&[]);
        handle_displays_clipboard_route(
            &ctx_os_off,
            "GET",
            BufReader::new(&mut get_stream3),
            0,
        )
        .unwrap();
        let (st3, json3) = get_stream3.parse_response();
        assert_eq!(st3, 403);
        assert_eq!(json3["error"], "clipboard_disabled");

        // 4. host.conf allow_clipboard = true + custom reader -> 200 allowed.
        std::fs::write(dir.join("host.conf"), "allow_clipboard = true\n").unwrap();
        let ctx_allowed = CompanionContext::new("AA".repeat(32))
            .with_identity_dir(dir.clone())
            .with_clipboard_reader(|| Ok(ClipboardReadOutcome::Text(Some("ok".to_string()))));
        let mut get_stream4 = MockStream::new(&[]);
        handle_displays_clipboard_route(
            &ctx_allowed,
            "GET",
            BufReader::new(&mut get_stream4),
            0,
        )
        .unwrap();
        let (st4, json4) = get_stream4.parse_response();
        assert_eq!(st4, 200);
        assert_eq!(json4["text"], "ok");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
