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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UiaControlKind {
    Edit,
    Document,
    TextHost,
}

fn classify_uia_focus_editable(
    kind: UiaControlKind,
    enabled: bool,
    focusable: bool,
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
            Some(false),
            "",
            "",
            false,
        ));
        assert!(classify_uia_focus_editable(
            UiaControlKind::Edit,
            true,
            true,
            None,
            "",
            "",
            false,
        ));
        // Read-only Edit via ValuePattern or ARIA must NOT trigger soft keyboard (B276)
        assert!(!classify_uia_focus_editable(
            UiaControlKind::Edit,
            true,
            true,
            Some(true),
            "",
            "",
            false,
        ));
        assert!(!classify_uia_focus_editable(
            UiaControlKind::Edit,
            true,
            true,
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
            Some(false),
            "",
            "",
            false,
        ));
        assert!(!classify_uia_focus_editable(
            UiaControlKind::Edit,
            true,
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
            Some(false),
            "",
            "",
            false,
        ));
        assert!(!classify_uia_focus_editable(
            UiaControlKind::Document,
            true,
            true,
            Some(true),
            "",
            "",
            false,
        ));
        assert!(!classify_uia_focus_editable(
            UiaControlKind::Document,
            true,
            true,
            Some(false),
            "",
            "readonly=true",
            false,
        ));
        assert!(!classify_uia_focus_editable(
            UiaControlKind::Document,
            true,
            true,
            None,
            "",
            "",
            false,
        ));
    }
}
