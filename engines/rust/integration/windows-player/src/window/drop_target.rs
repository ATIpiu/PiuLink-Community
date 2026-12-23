//! Windows OLE `IDropTarget` + UIPI allowlist for direct drag-and-drop file copy
//! into the PiuLink streaming window.
//!
//! Runs on the STA player window thread:
//! - Initializes OLE via `OleInitialize(None)` (RAII `OleGuard`).
//! - Calls `ChangeWindowMessageFilterEx` to allow `WM_DROPFILES`, `WM_COPYDATA`, and
//!   `0x0049` (`WM_COPYGLOBALDATA`) across UIPI integrity boundaries.
//! - Registers `#[implement(IDropTarget)]` via `RegisterDragDrop` and revokes on `WM_DESTROY`.
//! - Extracts `CF_HDROP` file/directory paths without blocking Explorer and forwards
//!   `{ paths, drop_nx, drop_ny }` over the control bridge.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::sync::mpsc;
use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{
    IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, OleInitialize, OleUninitialize, RegisterDragDrop,
    ReleaseStgMedium, RevokeDragDrop, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragAcceptFiles, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, PostMessageW, CHANGEFILTERSTRUCT, MSGFLT_ALLOW, WM_COPYDATA,
    WM_DROPFILES,
};
use windows_core::{implement, Result as WinResult};

/// Undocumented UIPI message required for `CF_HDROP` / OLE drag-and-drop from lower-integrity Explorer.
const WM_COPYGLOBALDATA: u32 = 0x0049;

/// Payload emitted from the OLE `IDropTarget` callbacks on the STA UI thread.
#[derive(Clone, Debug)]
pub(super) enum DropSignal {
    Hover { screen_x: i32, screen_y: i32 },
    Leave,
    Dropped {
        paths: Vec<String>,
        screen_x: i32,
        screen_y: i32,
    },
}

/// Structured drop event queued for `ipc::Bridge`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct DroppedFilesEvent {
    pub paths: Vec<String>,
    pub drop_nx: f32,
    pub drop_ny: f32,
}

/// Drop-hover state exposed on `State` for overlay feedback.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DropHoverState {
    pub nx: f32,
    pub ny: f32,
}

/// RAII guard for STA OLE initialization (`OleInitialize` / `OleUninitialize`).
pub(super) struct OleGuard {
    active: bool,
}

impl OleGuard {
    pub(super) fn initialize() -> Self {
        let active = unsafe { OleInitialize(None) }.is_ok();
        Self { active }
    }
}

impl Drop for OleGuard {
    fn drop(&mut self) {
        if self.active {
            unsafe { OleUninitialize() };
        }
    }
}

/// Allows drag-and-drop Win32 messages from standard-integrity Explorer when the player runs elevated.
pub(super) fn allow_uipi_drag_drop_messages(hwnd: windows_sys::Win32::Foundation::HWND) {
    let target = HWND(hwnd);
    unsafe {
        // Never mix DragAcceptFiles(TRUE) with RegisterDragDrop on the same HWND.
        DragAcceptFiles(target, false);
        for msg in [WM_DROPFILES, WM_COPYDATA, WM_COPYGLOBALDATA] {
            let mut filter = CHANGEFILTERSTRUCT {
                cbSize: std::mem::size_of::<CHANGEFILTERSTRUCT>() as u32,
                ExtStatus: Default::default(),
            };
            let _ = ChangeWindowMessageFilterEx(target, msg, MSGFLT_ALLOW, Some(&mut filter));
        }
    }
}

/// Converts a client-area coordinate into normalized `(nx, ny)` in `[0.0, 1.0]` relative to
/// the active video viewport rectangle (accounting for letterboxing/pillarboxing).
pub(super) fn normalize_drop_point(
    pt_client: (i32, i32),
    video_rect: windows_sys::Win32::Foundation::RECT,
) -> (f32, f32) {
    let width = (video_rect.right - video_rect.left).max(1) as f32;
    let height = (video_rect.bottom - video_rect.top).max(1) as f32;
    let nx = ((pt_client.0 - video_rect.left) as f32 / width).clamp(0.0, 1.0);
    let ny = ((pt_client.1 - video_rect.top) as f32 / height).clamp(0.0, 1.0);
    (nx, ny)
}

/// Converts a screen-space coordinate into client-area coordinates for `hwnd`.
pub(super) fn screen_to_client(
    hwnd: windows_sys::Win32::Foundation::HWND,
    screen_x: i32,
    screen_y: i32,
) -> (i32, i32) {
    let mut pt = POINT {
        x: screen_x,
        y: screen_y,
    };
    unsafe {
        let _ = ScreenToClient(HWND(hwnd), &mut pt);
    }
    (pt.x, pt.y)
}

fn file_descriptor_w_format() -> u16 {
    static FORMAT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *FORMAT.get_or_init(|| {
        let wide: Vec<u16> = "FileGroupDescriptorW\0".encode_utf16().collect();
        let id = unsafe { RegisterClipboardFormatW(windows_core::PCWSTR(wide.as_ptr())) };
        id as u16
    })
}

fn has_hdrop_or_virtual_files(data_obj: &IDataObject, allow_virtual: bool) -> bool {
    let hdrop_fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    if unsafe { data_obj.QueryGetData(&hdrop_fmt) }.is_ok() {
        return true;
    }
    if allow_virtual {
        let fgd_cf = file_descriptor_w_format();
        if fgd_cf != 0 {
            let fgd_fmt = FORMATETC {
                cfFormat: fgd_cf,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: (TYMED_HGLOBAL.0 | TYMED_ISTREAM.0) as u32,
            };
            if unsafe { data_obj.QueryGetData(&fgd_fmt) }.is_ok() {
                return true;
            }
        }
    }
    false
}

fn extract_hdrop_paths(data_obj: &IDataObject) -> Vec<String> {
    let fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    let Ok(mut medium) = (unsafe { data_obj.GetData(&fmt) }) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    unsafe {
        if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            let hdrop = HDROP(medium.u.hGlobal.0);
            if !hdrop.0.is_null() {
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                for index in 0..count {
                    let len = DragQueryFileW(hdrop, index, None);
                    if len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u16; len as usize + 1];
                    let copied = DragQueryFileW(hdrop, index, Some(&mut buf));
                    if copied == len {
                        let path = OsString::from_wide(&buf[..len as usize]);
                        if let Some(text) = path.to_str() {
                            if !text.is_empty() {
                                paths.push(text.to_owned());
                            }
                        }
                    }
                }
            }
        }
        ReleaseStgMedium(&mut medium);
    }
    paths
}

#[implement(IDropTarget)]
struct StreamWindowDropTarget {
    hwnd: HWND,
    notify_msg: u32,
    allow_virtual: bool,
    tx: mpsc::Sender<DropSignal>,
}

impl IDropTarget_Impl for StreamWindowDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: windows_core::Ref<'_, IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let supported = pdataobj
            .as_ref()
            .is_some_and(|obj| has_hdrop_or_virtual_files(obj, self.allow_virtual));
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = if supported {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        if supported {
            let _ = self.tx.send(DropSignal::Hover {
                screen_x: pt.x,
                screen_y: pt.y,
            });
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), self.notify_msg, Default::default(), Default::default());
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = DROPEFFECT_COPY;
            }
        }
        let _ = self.tx.send(DropSignal::Hover {
            screen_x: pt.x,
            screen_y: pt.y,
        });
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), self.notify_msg, Default::default(), Default::default());
        }
        Ok(())
    }

    fn DragLeave(&self) -> WinResult<()> {
        let _ = self.tx.send(DropSignal::Leave);
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), self.notify_msg, Default::default(), Default::default());
        }
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: windows_core::Ref<'_, IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let paths = pdataobj
            .as_ref()
            .map(extract_hdrop_paths)
            .unwrap_or_default();
        if !paths.is_empty() {
            if !pdweffect.is_null() {
                unsafe {
                    *pdweffect = DROPEFFECT_COPY;
                }
            }
            let _ = self.tx.send(DropSignal::Dropped {
                paths,
                screen_x: pt.x,
                screen_y: pt.y,
            });
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), self.notify_msg, Default::default(), Default::default());
            }
            return Ok(());
        }
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = DROPEFFECT_NONE;
            }
        }
        let _ = self.tx.send(DropSignal::Leave);
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), self.notify_msg, Default::default(), Default::default());
        }
        Ok(())
    }
}

/// Registers an OLE `IDropTarget` on `hwnd` and returns the receiver for drop signals.
pub(super) fn register_drop_target(
    hwnd: windows_sys::Win32::Foundation::HWND,
    notify_msg: u32,
    allow_virtual: bool,
) -> Option<mpsc::Receiver<DropSignal>> {
    allow_uipi_drag_drop_messages(hwnd);
    let (tx, rx) = mpsc::channel();
    let target: IDropTarget = StreamWindowDropTarget {
        hwnd: HWND(hwnd),
        notify_msg,
        allow_virtual,
        tx,
    }
    .into();
    match unsafe { RegisterDragDrop(HWND(hwnd), &target) } {
        Ok(()) => Some(rx),
        Err(err) => {
            eprintln!("PiuLink player: RegisterDragDrop failed: {err}");
            None
        }
    }
}

/// Revokes the OLE `IDropTarget` registered on `hwnd` (safe to call even if not registered).
pub(super) fn revoke_drop_target(hwnd: windows_sys::Win32::Foundation::HWND) {
    let _ = unsafe { RevokeDragDrop(HWND(hwnd)) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::RECT;

    #[test]
    fn normalize_drop_point_accounts_for_letterboxing_and_clamps() {
        // 16:9 video centered inside a 1920x1200 viewport -> top/bottom 60px black bars
        let video_rect = RECT {
            left: 0,
            top: 60,
            right: 1920,
            bottom: 1140,
        };
        let (nx, ny) = normalize_drop_point((960, 600), video_rect);
        assert!((nx - 0.5).abs() < 1e-4);
        assert!((ny - 0.5).abs() < 1e-4);

        // Top-left inside black bar clamps to (0.0, 0.0)
        assert_eq!(normalize_drop_point((0, 10), video_rect), (0.0, 0.0));
        // Bottom-right past video clamps to (1.0, 1.0)
        assert_eq!(normalize_drop_point((2100, 1200), video_rect), (1.0, 1.0));
    }

    #[test]
    fn normalize_drop_point_accounts_for_pillarboxing() {
        // 4:3 video centered inside a 1920x1080 viewport -> left/right 240px bars
        let video_rect = RECT {
            left: 240,
            top: 0,
            right: 1680,
            bottom: 1080,
        };
        let (nx, ny) = normalize_drop_point((600, 270), video_rect);
        assert!((nx - 0.25).abs() < 1e-4);
        assert!((ny - 0.25).abs() < 1e-4);
    }
}
