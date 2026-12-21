//! Read-only input hints for companion probes.
//!
//! The Android/iOS clients query `POST /v1/displays/input-status` with
//! `action: "textFocus"` right after a remote tap to decide whether the phone
//! soft keyboard should open. This module implements that probe for Windows.

use std::sync::mpsc;
use std::time::Duration;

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
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationValuePattern,
        UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_ValuePatternId,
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
        caret_visible() || uia_editable_focus()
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
            if init.is_err() {
                return false;
            }
            let _guard = ComGuard;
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
        if control_type != UIA_EditControlTypeId && control_type != UIA_DocumentControlTypeId {
            return false;
        }
        let enabled = element.CurrentIsEnabled().map(BOOL::as_bool).unwrap_or(false);
        let focusable = element
            .CurrentIsKeyboardFocusable()
            .map(BOOL::as_bool)
            .unwrap_or(false);
        if !enabled || !focusable {
            return false;
        }
        if control_type == UIA_EditControlTypeId {
            return true;
        }
        value_pattern_read_only(element) == Some(false)
    }

    unsafe fn value_pattern_read_only(element: &IUIAutomationElement) -> Option<bool> {
        let unknown = element.GetCurrentPattern(UIA_ValuePatternId).ok()?;
        let pattern: IUIAutomationValuePattern = unknown.cast().ok()?;
        let read_only = pattern.CurrentIsReadOnly().ok()?;
        Some(read_only.as_bool())
    }
}
