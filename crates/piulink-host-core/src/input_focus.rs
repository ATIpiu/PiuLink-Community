//! Read-only input hints for companion probes.
//!
//! The Android/iOS clients query `POST /v1/displays/input-status` with
//! `action: "textFocus"` right after a remote tap to decide whether the phone
//! soft keyboard should open. This module implements that probe for Windows.

#[cfg(windows)]
use std::sync::mpsc;
#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
const PROBE_TIMEOUT: Duration = Duration::from_millis(450);

/// Returns true when the foreground control currently has text input focus.
pub fn text_focus_active() -> bool {
    #[cfg(windows)]
    {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("piulink-text-focus".to_string())
            .spawn(move || {
                let _ = tx.send(platform::text_focus_active());
            });
        return rx.recv_timeout(PROBE_TIMEOUT).unwrap_or(false);
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
mod platform {
    use windows::core::Interface;
    use windows::core::BOOL;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern,
        IUIAutomationValuePattern, UIA_CustomControlTypeId, UIA_DocumentControlTypeId,
        UIA_EditControlTypeId, UIA_GroupControlTypeId, UIA_PaneControlTypeId, UIA_TextPatternId,
        UIA_ValuePatternId,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO,
    };

    struct ComGuard;

    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    pub(super) fn text_focus_active() -> bool {
        if lock_screen_or_secure_desktop_active() {
            return true;
        }
        caret_visible() || uia_editable_focus()
    }

    /// Detects the Windows lock screen / pre-login screen (`LogonUI.exe` on `Winlogon`).
    ///
    /// On the lock screen, `GetForegroundWindow()` and `IUIAutomation::GetFocusedElement()`
    /// run on the caller's desktop (`Default` or Session 0) and cannot see the `Winlogon`
    /// secure desktop, so they always return false. When the active console session is
    /// locked (or at the pre-login screen) or the input desktop is `Winlogon`, tapping
    /// the screen should open the client soft keyboard so the user can enter their
    /// PIN or password.
    fn lock_screen_or_secure_desktop_active() -> bool {
        if active_console_session_locked() {
            return true;
        }
        unsafe {
            use windows_sys::Win32::Foundation::{GetLastError, ERROR_ACCESS_DENIED};
            use windows_sys::Win32::System::StationsAndDesktops::{
                CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, DESKTOP_READOBJECTS,
                UOI_NAME,
            };
            let hdesk = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
            if hdesk.is_null() {
                let err = GetLastError();
                if err == ERROR_ACCESS_DENIED {
                    use std::sync::atomic::{AtomicBool, Ordering};
                    static LOGGED: AtomicBool = AtomicBool::new(false);
                    if !LOGGED.swap(true, Ordering::Relaxed) {
                        eprintln!(
                            "[input-focus] OpenInputDesktop returned ERROR_ACCESS_DENIED; assuming secure/locked desktop"
                        );
                    }
                    return true;
                }
                return false;
            }
            let mut bytes = 0u32;
            GetUserObjectInformationW(hdesk, UOI_NAME, std::ptr::null_mut(), 0, &mut bytes);
            let mut is_secure = false;
            if bytes > 0 {
                let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
                if GetUserObjectInformationW(
                    hdesk,
                    UOI_NAME,
                    buf.as_mut_ptr().cast(),
                    bytes,
                    &mut bytes,
                ) != 0
                {
                    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    let name = String::from_utf16_lossy(&buf[..len]);
                    is_secure = super::is_secure_desktop_name(&name);
                }
            }
            CloseDesktop(hdesk);
            is_secure
        }
    }

    fn active_console_session_locked() -> bool {
        unsafe {
            use windows_sys::Win32::System::RemoteDesktop::{
                WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSQuerySessionInformationW,
                WTSSessionInfoEx, WTSINFOEXW, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION,
            };
            let console_id = WTSGetActiveConsoleSessionId();
            let session_id = if console_id == u32::MAX {
                WTS_CURRENT_SESSION
            } else {
                console_id
            };
            let mut buffer = std::ptr::null_mut();
            let mut bytes = 0u32;
            if WTSQuerySessionInformationW(
                WTS_CURRENT_SERVER_HANDLE,
                session_id,
                WTSSessionInfoEx,
                &mut buffer,
                &mut bytes,
            ) == 0
                || buffer.is_null()
            {
                return false;
            }
            let locked = if (bytes as usize) >= std::mem::size_of::<WTSINFOEXW>() {
                let info = &*(buffer as *const WTSINFOEXW);
                info.Level == 1
                    && super::classify_session_lock_state(
                        info.Data.WTSInfoExLevel1.SessionState,
                        info.Data.WTSInfoExLevel1.SessionFlags,
                    )
            } else {
                false
            };
            WTSFreeMemory(buffer.cast());
            locked
        }
    }

    /// Fast path covering native Win32 edit controls and apps that create a
    /// system caret (Notepad, Explorer, dialogs, many browsers/Electron apps).
    fn caret_visible() -> bool {
        unsafe {
            let foreground = GetForegroundWindow();
            if foreground.0.is_null() {
                return false;
            }
            let thread = GetWindowThreadProcessId(foreground, None);
            if thread == 0 {
                return false;
            }
            let mut info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if GetGUIThreadInfo(thread, &mut info).is_err() {
                return false;
            }
            !info.hwndCaret.0.is_null()
        }
    }

    /// UIA fallback covering modern apps that render their own caret
    /// (Chromium, Electron, WinUI and contenteditable document surfaces).
    fn uia_editable_focus() -> bool {
        unsafe {
            let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            // If COM is already initialized on this thread (e.g. MTA = RPC_E_CHANGED_MODE),
            // we can still use UIAutomation without calling CoUninitialize.
            let _guard = init.is_ok().then_some(ComGuard);
            let Ok(automation): Result<IUIAutomation, _> =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            else {
                return false;
            };
            let Ok(focused) = automation.GetFocusedElement() else {
                return false;
            };
            element_is_editable(&focused)
        }
    }

    unsafe fn element_is_editable(element: &IUIAutomationElement) -> bool {
        let Ok(control_type) = element.CurrentControlType() else {
            return false;
        };
        let kind = if control_type == UIA_EditControlTypeId {
            super::UiaControlKind::Edit
        } else if control_type == UIA_DocumentControlTypeId {
            super::UiaControlKind::Document
        } else if control_type == UIA_GroupControlTypeId
            || control_type == UIA_PaneControlTypeId
            || control_type == UIA_CustomControlTypeId
        {
            super::UiaControlKind::TextHost
        } else {
            return false;
        };
        let enabled = element.CurrentIsEnabled().map(BOOL::as_bool).unwrap_or(false);
        let focusable = element
            .CurrentIsKeyboardFocusable()
            .map(BOOL::as_bool)
            .unwrap_or(false);
        if !enabled || !focusable {
            return false;
        }
        let is_password = element
            .CurrentIsPassword()
            .map(BOOL::as_bool)
            .unwrap_or(false);
        let aria_properties = element
            .CurrentAriaProperties()
            .map(|value| value.to_string())
            .unwrap_or_default();
        let value_read_only = match kind {
            super::UiaControlKind::Edit | super::UiaControlKind::Document => {
                value_pattern_read_only(element)
            }
            super::UiaControlKind::TextHost => None,
        };
        let (class_name, has_text) = if matches!(kind, super::UiaControlKind::TextHost) {
            let class_name = element
                .CurrentClassName()
                .map(|value| value.to_string())
                .unwrap_or_default();
            (class_name, has_text_pattern(element))
        } else {
            (String::new(), false)
        };
        super::classify_uia_focus_editable(
            kind,
            enabled,
            focusable,
            is_password,
            value_read_only,
            &class_name,
            &aria_properties,
            has_text,
        )
    }

    unsafe fn has_text_pattern(element: &IUIAutomationElement) -> bool {
        let Ok(unknown) = element.GetCurrentPattern(UIA_TextPatternId) else {
            return false;
        };
        let Ok(_pattern): Result<IUIAutomationTextPattern, _> = unknown.cast() else {
            return false;
        };
        true
    }

    unsafe fn value_pattern_read_only(element: &IUIAutomationElement) -> Option<bool> {
        let unknown = element.GetCurrentPattern(UIA_ValuePatternId).ok()?;
        let pattern: IUIAutomationValuePattern = unknown.cast().ok()?;
        let read_only = pattern.CurrentIsReadOnly().ok()?;
        Some(read_only.as_bool())
    }
}

const WTS_STATE_CONNECTED: i32 = 1;
const WTS_FLAGS_LOCK: i32 = 0;
const WTS_FLAGS_UNLOCK: i32 = 1;

fn classify_session_lock_state(session_state: i32, session_flags: i32) -> bool {
    if session_flags == WTS_FLAGS_LOCK {
        return true;
    }
    session_state == WTS_STATE_CONNECTED && session_flags != WTS_FLAGS_UNLOCK
}

fn is_secure_desktop_name(name: &str) -> bool {
    name.trim().eq_ignore_ascii_case("Winlogon")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UiaControlKind {
    Edit,
    Document,
    TextHost,
}

#[allow(clippy::too_many_arguments)]
fn classify_uia_focus_editable(
    kind: UiaControlKind,
    enabled: bool,
    focusable: bool,
    is_password: bool,
    value_read_only: Option<bool>,
    class_name: &str,
    aria_properties: &str,
    has_text_pattern: bool,
) -> bool {
    if !enabled || !focusable {
        return false;
    }
    if aria_property_is(aria_properties, "readonly", "true") {
        return false;
    }
    if is_password {
        return value_read_only != Some(true);
    }
    match kind {
        UiaControlKind::Edit => value_read_only != Some(true),
        UiaControlKind::Document => value_read_only == Some(false),
        UiaControlKind::TextHost => {
            editable_group_surface(class_name, aria_properties, has_text_pattern)
        }
    }
}

/// Rich-text editors such as ProseMirror/tiptap (used by QQ NT and Doubao)
/// expose their focused contenteditable surface as a UIA Group with TextPattern
/// instead of an Edit control, and do not expose ValuePattern.
fn editable_group_surface(
    class_name: &str,
    aria_properties: &str,
    has_text_pattern: bool,
) -> bool {
    if !has_text_pattern || aria_property_is(aria_properties, "readonly", "true") {
        return false;
    }
    group_class_is_rich_text_editor(class_name)
        || aria_property_is(aria_properties, "multiline", "true")
}

fn aria_property_is(aria_properties: &str, name: &str, value: &str) -> bool {
    aria_properties.split(';').any(|property| {
        let Some((key, actual)) = property.split_once('=') else {
            return false;
        };
        key.trim().eq_ignore_ascii_case(name) && actual.trim().eq_ignore_ascii_case(value)
    })
}

fn group_class_is_rich_text_editor(class_name: &str) -> bool {
    let class_name = class_name.to_ascii_lowercase();
    [
        "prosemirror",
        "tiptap",
        "ql-editor",
        "ck-editor__editable",
        "cm-content",
        "drafteditor",
    ]
    .iter()
    .any(|marker| class_name.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prosemirror_group_is_editable_text_surface() {
        assert!(editable_group_surface(
            "ProseMirror is-empty ExEditor-qq-msg-editor ProseMirror-focused",
            "expanded=false;multiline=true;multiselectable=false;required=false;hasactions=false",
            true,
        ));
        assert!(editable_group_surface(
            "tiptap ProseMirror ProseMirror-focused",
            "multiline=true",
            true,
        ));
    }

    #[test]
    fn readonly_or_non_text_group_is_not_editable() {
        assert!(!editable_group_surface(
            "ProseMirror",
            "readonly=true;multiline=true",
            true,
        ));
        assert!(!editable_group_surface("ProseMirror", "multiline=true", false));
        assert!(!editable_group_surface("SomePanel", "expanded=false", true));
    }

    #[test]
    fn edit_and_document_respect_readonly_enabled_and_focusable() {
        // Editable Edit (ValuePattern reports writable or absent)
        assert!(classify_uia_focus_editable(
            UiaControlKind::Edit,
            true,
            true,
            false,
            Some(false),
            "",
            "",
            false,
        ));
        assert!(classify_uia_focus_editable(
            UiaControlKind::Edit,
            true,
            true,
            false,
            None,
            "",
            "",
            false,
        ));
        // Password fields (e.g. LogonUI / UAC / WinUI PasswordBox) must trigger soft keyboard
        assert!(classify_uia_focus_editable(
            UiaControlKind::TextHost,
            true,
            true,
            true,
            None,
            "PasswordBox",
            "",
            false,
        ));
        // Read-only Edit via ValuePattern or ARIA must NOT trigger soft keyboard (B276)
        assert!(!classify_uia_focus_editable(
            UiaControlKind::Edit,
            true,
            true,
            false,
            Some(true),
            "",
            "",
            false,
        ));
        assert!(!classify_uia_focus_editable(
            UiaControlKind::Edit,
            true,
            true,
            false,
            None,
            "",
            "readonly=true",
            false,
        ));
        // Disabled or non-focusable Edit must NOT trigger soft keyboard
        assert!(!classify_uia_focus_editable(
            UiaControlKind::Edit,
            false,
            true,
            false,
            Some(false),
            "",
            "",
            false,
        ));
        assert!(!classify_uia_focus_editable(
            UiaControlKind::Edit,
            true,
            false,
            false,
            Some(false),
            "",
            "",
            false,
        ));
        // Document requires explicit writable ValuePattern and non-readonly ARIA
        assert!(classify_uia_focus_editable(
            UiaControlKind::Document,
            true,
            true,
            false,
            Some(false),
            "",
            "",
            false,
        ));
        assert!(!classify_uia_focus_editable(
            UiaControlKind::Document,
            true,
            true,
            false,
            Some(true),
            "",
            "",
            false,
        ));
        assert!(!classify_uia_focus_editable(
            UiaControlKind::Document,
            true,
            true,
            false,
            Some(false),
            "",
            "readonly=true",
            false,
        ));
        assert!(!classify_uia_focus_editable(
            UiaControlKind::Document,
            true,
            true,
            false,
            None,
            "",
            "",
            false,
        ));
    }

    #[test]
    fn lock_screen_and_winlogon_desktop_detection() {
        // Unlocked active session
        assert!(!classify_session_lock_state(0, WTS_FLAGS_UNLOCK));
        // Locked active session (Win+L)
        assert!(classify_session_lock_state(0, WTS_FLAGS_LOCK));
        // Pre-login screen (WTSConnected before any user unlocks)
        assert!(classify_session_lock_state(WTS_STATE_CONNECTED, -1));
        assert!(classify_session_lock_state(WTS_STATE_CONNECTED, WTS_FLAGS_LOCK));
        // Secure desktop name matching
        assert!(is_secure_desktop_name("Winlogon"));
        assert!(is_secure_desktop_name("winlogon"));
        assert!(!is_secure_desktop_name("Default"));
    }
}
