//! Read-only input hints for companion probes.
//!
//! The Android/iOS clients query `POST /v1/displays/input-status` with
//! `action: "textFocus"` right after a remote tap to decide whether the phone
//! soft keyboard should open. This module implements that probe for Windows.

#[cfg(windows)]
use std::sync::{mpsc, Mutex};
#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
const PROBE_TIMEOUT: Duration = Duration::from_millis(450);

#[cfg(windows)]
static PROBE_WORKER: Mutex<Option<mpsc::Sender<mpsc::Sender<bool>>>> = Mutex::new(None);

#[cfg(windows)]
fn spawn_probe_worker() -> Option<mpsc::Sender<mpsc::Sender<bool>>> {
    let (req_tx, req_rx) = mpsc::channel::<mpsc::Sender<bool>>();
    std::thread::Builder::new()
        .name("piulink-text-focus".to_string())
        .spawn(move || {
            while let Ok(reply_tx) = req_rx.recv() {
                let active = platform::text_focus_active();
                let _ = reply_tx.send(active);
            }
        })
        .ok()?;
    Some(req_tx)
}

/// Returns true when the foreground control currently has text input focus.
pub fn text_focus_active() -> bool {
    #[cfg(windows)]
    {
        let (reply_tx, reply_rx) = mpsc::channel();
        let sent = {
            let mut slot = PROBE_WORKER.lock().unwrap_or_else(|e| e.into_inner());
            let mut ok = slot
                .as_ref()
                .is_some_and(|tx| tx.send(reply_tx.clone()).is_ok());
            if !ok {
                *slot = spawn_probe_worker();
                ok = slot
                    .as_ref()
                    .is_some_and(|tx| tx.send(reply_tx).is_ok());
            }
            ok
        };
        if !sent {
            return false;
        }
        match reply_rx.recv_timeout(PROBE_TIMEOUT) {
            Ok(active) => return active,
            Err(_) => {
                // Worker hung or disconnected; detach it so the next probe spawns a fresh thread.
                if let Ok(mut slot) = PROBE_WORKER.lock() {
                    *slot = None;
                }
                return false;
            }
        }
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
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern,
        IUIAutomationValuePattern, UIA_CustomControlTypeId, UIA_DocumentControlTypeId,
        UIA_EditControlTypeId, UIA_GroupControlTypeId, UIA_PaneControlTypeId, UIA_TextPatternId,
        UIA_ValuePatternId, UIA_WindowControlTypeId,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetWindowRect,
        GetWindowThreadProcessId, GUITHREADINFO,
    };

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum UiaFocusProbe {
        EditableAtPointer,
        NotEditableOrOutsidePointer,
        Unavailable,
    }

    struct ComGuard;

    impl Drop for ComGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    struct CachedUia {
        // Field drop order matters: release COM interface before CoUninitialize runs.
        automation: Option<IUIAutomation>,
        _com_guard: Option<ComGuard>,
    }

    impl CachedUia {
        fn new() -> Self {
            unsafe {
                let init = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                // If COM is already initialized on this thread (e.g. MTA = RPC_E_CHANGED_MODE),
                // we can still use UIAutomation without calling CoUninitialize.
                let com_guard = init.is_ok().then_some(ComGuard);
                let automation =
                    CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok();
                Self {
                    automation,
                    _com_guard: com_guard,
                }
            }
        }

        fn get_or_create(&mut self) -> Option<IUIAutomation> {
            if self.automation.is_none() {
                self.automation =
                    unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok() };
            }
            self.automation.clone()
        }
    }

    thread_local! {
        static THREAD_UIA: std::cell::RefCell<Option<CachedUia>> = const { std::cell::RefCell::new(None) };
    }

    fn cached_uia_automation() -> Option<IUIAutomation> {
        THREAD_UIA.with(|cell| {
            let mut slot = cell.borrow_mut();
            let cached = slot.get_or_insert_with(CachedUia::new);
            cached.get_or_create()
        })
    }

    pub(super) fn text_focus_active() -> bool {
        if lock_screen_or_secure_desktop_active() {
            return true;
        }
        let cursor = get_cursor_pos();
        match uia_editable_focus(cursor) {
            UiaFocusProbe::EditableAtPointer => true,
            UiaFocusProbe::NotEditableOrOutsidePointer => false,
            UiaFocusProbe::Unavailable => caret_visible(cursor),
        }
    }

    fn get_cursor_pos() -> Option<(i32, i32)> {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
            Some((pt.x, pt.y))
        } else {
            None
        }
    }

    fn client_rect_in_screen(hwnd: windows::Win32::Foundation::HWND) -> Option<RECT> {
        let mut rc = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut rc) }.is_err() {
            return None;
        }
        let mut tl = windows_sys::Win32::Foundation::POINT {
            x: rc.left,
            y: rc.top,
        };
        let mut br = windows_sys::Win32::Foundation::POINT {
            x: rc.right,
            y: rc.bottom,
        };
        let raw_hwnd = hwnd.0 as windows_sys::Win32::Foundation::HWND;
        if unsafe { windows_sys::Win32::Graphics::Gdi::ClientToScreen(raw_hwnd, &mut tl) } == 0
            || unsafe { windows_sys::Win32::Graphics::Gdi::ClientToScreen(raw_hwnd, &mut br) } == 0
        {
            return None;
        }
        Some(RECT {
            left: tl.x,
            top: tl.y,
            right: br.x,
            bottom: br.y,
        })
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

    /// Win32 caret fallback for native edit controls and apps without UIA editable metadata.
    /// Requires the pointer to be inside the caret's control bounds (and near the caret when
    /// a top-level window owns the caret directly) so passive auto-focus on window activation
    /// does not pop up the mobile soft keyboard.
    fn caret_visible(cursor: Option<(i32, i32)>) -> bool {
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
            if info.hwndCaret.0.is_null() {
                return false;
            }
            let Some((px, py)) = cursor else {
                return true;
            };
            let mut rect = RECT::default();
            if GetWindowRect(info.hwndCaret, &mut rect).is_ok()
                && super::rect_is_meaningful(rect.left, rect.top, rect.right, rect.bottom)
                && !super::pointer_hits_rect(
                    px,
                    py,
                    rect.left,
                    rect.top,
                    rect.right,
                    rect.bottom,
                    super::POINTER_HIT_MARGIN_PX,
                )
            {
                return false;
            }
            if info.hwndCaret == foreground {
                let raw_hwnd = info.hwndCaret.0 as windows_sys::Win32::Foundation::HWND;
                let mut tl = windows_sys::Win32::Foundation::POINT {
                    x: info.rcCaret.left,
                    y: info.rcCaret.top,
                };
                let mut br = windows_sys::Win32::Foundation::POINT {
                    x: info.rcCaret.right,
                    y: info.rcCaret.bottom,
                };
                if (info.rcCaret.right > info.rcCaret.left || info.rcCaret.bottom > info.rcCaret.top)
                    && windows_sys::Win32::Graphics::Gdi::ClientToScreen(raw_hwnd, &mut tl) != 0
                    && windows_sys::Win32::Graphics::Gdi::ClientToScreen(raw_hwnd, &mut br) != 0
                {
                    return super::pointer_near_caret(px, py, tl.x, tl.y, br.x, br.y);
                }
            }
            true
        }
    }

    /// UIA primary probe covering modern and native controls.
    /// Verifies both that the focused control is editable AND that the pointer currently lies
    /// within that control's screen bounds, preventing passive window-open auto-focus from
    /// popping up the mobile soft keyboard.
    fn uia_editable_focus(cursor: Option<(i32, i32)>) -> UiaFocusProbe {
        unsafe {
            let Some(automation) = cached_uia_automation() else {
                return UiaFocusProbe::Unavailable;
            };
            let Ok(focused) = automation.GetFocusedElement() else {
                return UiaFocusProbe::Unavailable;
            };
            let Ok(control_type) = focused.CurrentControlType() else {
                return UiaFocusProbe::Unavailable;
            };
            if !element_is_editable(&focused) {
                if control_type == UIA_PaneControlTypeId
                    || control_type == UIA_WindowControlTypeId
                    || control_type == UIA_GroupControlTypeId
                    || control_type == UIA_CustomControlTypeId
                {
                    return UiaFocusProbe::Unavailable;
                }
                return UiaFocusProbe::NotEditableOrOutsidePointer;
            }
            let Some((px, py)) = cursor else {
                return UiaFocusProbe::EditableAtPointer;
            };
            if let Ok(rect) = focused.CurrentBoundingRectangle() {
                if super::rect_is_meaningful(rect.left, rect.top, rect.right, rect.bottom) {
                    return if super::pointer_hits_rect(
                        px,
                        py,
                        rect.left,
                        rect.top,
                        rect.right,
                        rect.bottom,
                        super::POINTER_HIT_MARGIN_PX,
                    ) {
                        UiaFocusProbe::EditableAtPointer
                    } else {
                        UiaFocusProbe::NotEditableOrOutsidePointer
                    };
                }
            }
            // Fallback for hidden 0x0 / 1x1 editor proxies (e.g. Monaco/xterm hidden textarea):
            // at minimum require the pointer to be inside the foreground window's client area
            // (so clicking the taskbar, another window, or a title bar will not trigger IME).
            let foreground = GetForegroundWindow();
            if !foreground.0.is_null() {
                if let Some(client) = client_rect_in_screen(foreground) {
                    if super::rect_is_meaningful(
                        client.left,
                        client.top,
                        client.right,
                        client.bottom,
                    ) && !super::pointer_hits_rect(
                        px,
                        py,
                        client.left,
                        client.top,
                        client.right,
                        client.bottom,
                        0,
                    ) {
                        return UiaFocusProbe::NotEditableOrOutsidePointer;
                    }
                }
            }
            UiaFocusProbe::EditableAtPointer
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

const POINTER_HIT_MARGIN_PX: i32 = 12;
const MIN_CONTROL_EXTENT_PX: i32 = 10;
const TOP_LEVEL_CARET_MARGIN_X_PX: i32 = 160;
const TOP_LEVEL_CARET_MARGIN_Y_PX: i32 = 64;

fn rect_is_meaningful(left: i32, top: i32, right: i32, bottom: i32) -> bool {
    right.saturating_sub(left) >= MIN_CONTROL_EXTENT_PX
        && bottom.saturating_sub(top) >= MIN_CONTROL_EXTENT_PX
}

fn pointer_hits_rect(
    px: i32,
    py: i32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    margin: i32,
) -> bool {
    if right <= left || bottom <= top {
        return false;
    }
    px >= left.saturating_sub(margin)
        && px <= right.saturating_add(margin)
        && py >= top.saturating_sub(margin)
        && py <= bottom.saturating_add(margin)
}

fn pointer_near_caret(
    px: i32,
    py: i32,
    caret_left: i32,
    caret_top: i32,
    caret_right: i32,
    caret_bottom: i32,
) -> bool {
    let left = caret_left.min(caret_right);
    let right = caret_left.max(caret_right);
    let top = caret_top.min(caret_bottom);
    let bottom = caret_top.max(caret_bottom);
    px >= left.saturating_sub(TOP_LEVEL_CARET_MARGIN_X_PX)
        && px <= right.saturating_add(TOP_LEVEL_CARET_MARGIN_X_PX)
        && py >= top.saturating_sub(TOP_LEVEL_CARET_MARGIN_Y_PX)
        && py <= bottom.saturating_add(TOP_LEVEL_CARET_MARGIN_Y_PX)
}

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

    #[test]
    fn pointer_hit_rejects_passive_auto_focus_outside_input_bounds() {
        // Simulated input box at (600, 900) .. (1400, 960)
        assert!(rect_is_meaningful(600, 900, 1400, 960));
        // Direct click inside input box or within 12px border margin -> active
        assert!(pointer_hits_rect(950, 930, 600, 900, 1400, 960, POINTER_HIT_MARGIN_PX));
        assert!(pointer_hits_rect(590, 900, 600, 900, 1400, 960, POINTER_HIT_MARGIN_PX));
        // Clicking taskbar (y=2130), window title bar (y=20), or sidebar contact (x=200) -> rejected
        assert!(!pointer_hits_rect(950, 2130, 600, 900, 1400, 960, POINTER_HIT_MARGIN_PX));
        assert!(!pointer_hits_rect(950, 20, 600, 900, 1400, 960, POINTER_HIT_MARGIN_PX));
        assert!(!pointer_hits_rect(200, 930, 600, 900, 1400, 960, POINTER_HIT_MARGIN_PX));
        // Degenerate / hidden 1x1 proxy rect is not treated as meaningful
        assert!(!rect_is_meaningful(0, 0, 1, 1));
        assert!(!rect_is_meaningful(100, 100, 100, 100));
        // Top-level caret proximity allows clicks near the caret and rejects far-away clicks
        assert!(pointer_near_caret(720, 920, 700, 910, 702, 930));
        assert!(!pointer_near_caret(150, 30, 700, 910, 702, 930));
    }
}
