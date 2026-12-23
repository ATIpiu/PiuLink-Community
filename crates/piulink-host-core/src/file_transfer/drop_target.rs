//! `PIULINK2` / `PIUDIR02` drop-target protocol extension and Host-side
//! cursor-location directory resolution (Desktop, Explorer active tab, or Inbox + Clipboard fallback).
//!
//! Security boundary: never resolve or write to arbitrary user-selected directories when running
//! inside Session 0 / `NT AUTHORITY\SYSTEM`. In that case, safely fall back to the configured
//! `inbox_dir`.

use super::manager::validate_no_reparse_components;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const TRANSFER_MAGIC_FILE_V2: &[u8; 8] = b"PIULINK2";
pub const TRANSFER_MAGIC_DIR_V2: &[u8; 8] = b"PIUDIR02";
pub const V2_EXTENSION_BYTES: usize = 28;

/// Resolve drop target directory from normalized cursor coordinates `(drop_nx, drop_ny)`.
pub const DROP_FLAG_RESOLVE_CURSOR_DIR: u32 = 1 << 0;
/// Automatically rename on collision (`file (2).ext`).
pub const DROP_FLAG_AUTO_RENAME: u32 = 1 << 1;
/// When falling back to `inbox_dir` (e.g. non-Explorer foreground window), also place the saved
/// path onto the remote clipboard as `CF_HDROP` so the user can press `Ctrl+V` immediately.
pub const DROP_FLAG_CLIPBOARD_FALLBACK: u32 = 1 << 2;

/// 28-byte V2 extension header following the UTF-8 filename in `PIULINK2` / `PIUDIR02`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropExtensionV2 {
    pub drop_nx: f32,
    pub drop_ny: f32,
    pub flags: u32,
    pub transfer_id: [u8; 16],
}

impl DropExtensionV2 {
    pub fn inbox_default(transfer_id: [u8; 16]) -> Self {
        Self {
            drop_nx: -1.0,
            drop_ny: -1.0,
            flags: DROP_FLAG_AUTO_RENAME,
            transfer_id,
        }
    }

    pub fn for_drop(drop_nx: f32, drop_ny: f32, transfer_id: [u8; 16]) -> Self {
        Self {
            drop_nx: drop_nx.clamp(0.0, 1.0),
            drop_ny: drop_ny.clamp(0.0, 1.0),
            flags: DROP_FLAG_RESOLVE_CURSOR_DIR
                | DROP_FLAG_AUTO_RENAME
                | DROP_FLAG_CLIPBOARD_FALLBACK,
            transfer_id,
        }
    }

    pub fn has_valid_coords(&self) -> bool {
        self.drop_nx.is_finite()
            && self.drop_ny.is_finite()
            && (0.0..=1.0).contains(&self.drop_nx)
            && (0.0..=1.0).contains(&self.drop_ny)
    }

    pub fn encode(&self) -> [u8; V2_EXTENSION_BYTES] {
        let mut out = [0u8; V2_EXTENSION_BYTES];
        out[0..4].copy_from_slice(&self.drop_nx.to_be_bytes());
        out[4..8].copy_from_slice(&self.drop_ny.to_be_bytes());
        out[8..12].copy_from_slice(&self.flags.to_be_bytes());
        out[12..28].copy_from_slice(&self.transfer_id);
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != V2_EXTENSION_BYTES {
            return None;
        }
        let drop_nx = f32::from_be_bytes(bytes[0..4].try_into().ok()?);
        let drop_ny = f32::from_be_bytes(bytes[4..8].try_into().ok()?);
        let flags = u32::from_be_bytes(bytes[8..12].try_into().ok()?);
        let mut transfer_id = [0u8; 16];
        transfer_id.copy_from_slice(&bytes[12..28]);
        Some(Self {
            drop_nx,
            drop_ny,
            flags,
            transfer_id,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropTargetKind {
    Desktop,
    ExplorerFolder,
    InboxWithClipboard,
    Inbox,
}

impl DropTargetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::ExplorerFolder => "explorer_folder",
            Self::InboxWithClipboard => "inbox_with_clipboard",
            Self::Inbox => "inbox",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedDropTarget {
    pub directory: PathBuf,
    pub kind: DropTargetKind,
    pub set_clipboard: bool,
}

/// JSON metadata returned in the `PIULINK2` / `PIUDIR02` response frame:
/// `[status: u8][meta_json_len: u16 BE][meta_json]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferAckMetaV2 {
    pub resolved_dir: String,
    pub target_kind: String,
    pub file_name: String,
}

/// Returns `true` when the current process is running in Session 0 or under `NT AUTHORITY\SYSTEM`.
/// Arbitrary user-chosen drop directories must never be written directly as `SYSTEM`.
pub fn is_running_as_system_or_session0() -> bool {
    #[cfg(windows)]
    {
        win_impl::is_running_as_system_or_session0()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Resolves the destination directory for an incoming `PIULINK2` / `PIUDIR02` drop.
pub fn resolve_drop_target(ext: &DropExtensionV2, inbox_dir: &Path) -> ResolvedDropTarget {
    let wants_cursor = (ext.flags & DROP_FLAG_RESOLVE_CURSOR_DIR) != 0 && ext.has_valid_coords();
    let wants_clipboard = (ext.flags & DROP_FLAG_CLIPBOARD_FALLBACK) != 0;

    if !wants_cursor || is_running_as_system_or_session0() {
        return ResolvedDropTarget {
            directory: inbox_dir.to_path_buf(),
            kind: DropTargetKind::Inbox,
            set_clipboard: false,
        };
    }

    #[cfg(windows)]
    {
        if let Some((dir, kind)) = win_impl::resolve_cursor_target_dir(ext.drop_nx, ext.drop_ny) {
            if dir.is_dir() && validate_no_reparse_components(&dir).is_ok() {
                return ResolvedDropTarget {
                    directory: dir,
                    kind,
                    set_clipboard: false,
                };
            }
        }
        ResolvedDropTarget {
            directory: inbox_dir.to_path_buf(),
            kind: if wants_clipboard {
                DropTargetKind::InboxWithClipboard
            } else {
                DropTargetKind::Inbox
            },
            set_clipboard: wants_clipboard,
        }
    }

    #[cfg(not(windows))]
    {
        let _ = wants_clipboard;
        ResolvedDropTarget {
            directory: inbox_dir.to_path_buf(),
            kind: DropTargetKind::Inbox,
            set_clipboard: false,
        }
    }
}

/// Notifies Windows Explorer immediately that a file or directory was created so Desktop and
/// open Explorer folders refresh without delay.
pub fn notify_shell_item_created(path: &Path, is_dir: bool) {
    #[cfg(windows)]
    {
        if !is_running_as_system_or_session0() {
            win_impl::notify_shell_item_created(path, is_dir);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (path, is_dir);
    }
}

/// Places one or more local file/directory paths onto the Windows clipboard as `CF_HDROP`
/// so the user can immediately press `Ctrl+V` in any target application.
pub fn place_paths_on_clipboard_hdrop(paths: &[PathBuf]) -> bool {
    if paths.is_empty() || is_running_as_system_or_session0() {
        return false;
    }
    #[cfg(windows)]
    {
        win_impl::place_paths_on_clipboard_hdrop(paths)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
mod win_impl {
    use super::DropTargetKind;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use windows::core::{Interface, BOOL};
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND, MAX_PATH, POINT, S_FALSE, S_OK};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IServiceProvider,
        CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Ole::CF_HDROP;
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, IFolderView, IPersistFolder2, IShellBrowser, IShellWindows,
        IWebBrowserApp, SHChangeNotify, SHGetKnownFolderPath, SHGetPathFromIDListW,
        SID_STopLevelBrowser, ShellWindows, DROPFILES, KNOWN_FOLDER_FLAG, SHCNE_CREATE,
        SHCNE_MKDIR, SHCNF_FLUSH, SHCNF_PATHW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetAncestor, GetClassNameW, GetSystemMetrics, IsChild, WindowFromPoint,
        GA_ROOT, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };

    struct ComStaGuard {
        should_uninit: bool,
    }

    impl ComStaGuard {
        fn enter() -> Self {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Self {
                should_uninit: hr == S_OK || hr == S_FALSE,
            }
        }
    }

    impl Drop for ComStaGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub(super) fn is_running_as_system_or_session0() -> bool {
        use std::ptr::null_mut;
        use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
        use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
        use windows_sys::Win32::Security::{
            GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER,
        };
        use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, GetCurrentProcessId, OpenProcessToken,
        };

        unsafe {
            let mut session_id: u32 = 0;
            if ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) != 0 && session_id == 0
            {
                return true;
            }
            let mut token = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let mut needed = 0u32;
            GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed);
            if needed == 0 || needed > 65536 {
                CloseHandle(token);
                return false;
            }
            let mut buf = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
            let ok = GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr().cast(),
                needed,
                &mut needed,
            );
            CloseHandle(token);
            if ok == 0 {
                return false;
            }
            let user = &*buf.as_ptr().cast::<TOKEN_USER>();
            let mut sid_ptr = null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut sid_ptr) == 0 || sid_ptr.is_null() {
                return false;
            }
            let len = (0..256).take_while(|&i| *sid_ptr.add(i) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(sid_ptr, len));
            LocalFree(sid_ptr.cast());
            sid.eq_ignore_ascii_case("S-1-5-18")
        }
    }

    fn normalized_to_virtual_screen_point(nx: f32, ny: f32) -> POINT {
        let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1);
        let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(1);
        let x = vx + ((nx.clamp(0.0, 1.0) * (vw - 1) as f32).round() as i32);
        let y = vy + ((ny.clamp(0.0, 1.0) * (vh - 1) as f32).round() as i32);
        POINT { x, y }
    }

    fn window_class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 128];
        let len = unsafe { GetClassNameW(hwnd, &mut buf) };
        if len <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len as usize])
    }

    fn is_desktop_window(hit_hwnd: HWND, root_hwnd: HWND) -> bool {
        let hit_class = window_class_name(hit_hwnd);
        let root_class = window_class_name(root_hwnd);
        if matches!(
            root_class.as_str(),
            "Progman" | "WorkerW"
        ) || matches!(
            hit_class.as_str(),
            "Progman" | "WorkerW" | "SHELLDLL_DefView"
        ) {
            return true;
        }
        let def_view_class: Vec<u16> = "SHELLDLL_DefView\0".encode_utf16().collect();
        let def_view = unsafe {
            FindWindowExW(
                Some(root_hwnd),
                None,
                windows::core::PCWSTR(def_view_class.as_ptr()),
                None,
            )
        };
        def_view.is_ok_and(|h| !h.0.is_null())
    }

    fn known_desktop_dir() -> Option<PathBuf> {
        let pwstr = unsafe { SHGetKnownFolderPath(&FOLDERID_Desktop, KNOWN_FOLDER_FLAG(0), None) }
            .ok()?;
        let path = unsafe { pwstr.to_string() }.ok().map(PathBuf::from);
        unsafe { CoTaskMemFree(Some(pwstr.0.cast())) };
        path
    }

    fn resolve_explorer_folder(hit_hwnd: HWND, root_hwnd: HWND) -> Option<PathBuf> {
        let _com = ComStaGuard::enter();
        let shell_windows: IShellWindows =
            unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.ok()?;
        let count = unsafe { shell_windows.Count() }.ok()?;

        let mut fallback_match: Option<PathBuf> = None;

        for idx in 0..count {
            let var = VARIANT::from(idx);
            let Ok(disp) = (unsafe { shell_windows.Item(&var) }) else {
                continue;
            };
            let Ok(web) = disp.cast::<IWebBrowserApp>() else {
                continue;
            };
            let Ok(win_hwnd) = (unsafe { web.HWND() }) else {
                continue;
            };
            if win_hwnd.0 != root_hwnd.0 as isize {
                continue;
            }
            let Ok(sp) = disp.cast::<IServiceProvider>() else {
                continue;
            };
            let Ok(browser) = (unsafe { sp.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) })
            else {
                continue;
            };
            let Ok(shell_view) = (unsafe { browser.QueryActiveShellView() }) else {
                continue;
            };
            let view_matches_hit = unsafe { shell_view.GetWindow() }.is_ok_and(|view_hwnd| {
                view_hwnd == hit_hwnd || unsafe { IsChild(view_hwnd, hit_hwnd) }.as_bool()
            });
            let Ok(folder_view) = shell_view.cast::<IFolderView>() else {
                continue;
            };
            let Ok(persist_folder) = (unsafe { folder_view.GetFolder::<IPersistFolder2>() }) else {
                continue;
            };
            let Ok(pidl) = (unsafe { persist_folder.GetCurFolder() }) else {
                continue;
            };
            if pidl.is_null() {
                continue;
            }
            let mut path_buf = [0u16; MAX_PATH as usize];
            let ok = unsafe { SHGetPathFromIDListW(pidl, &mut path_buf) }.as_bool();
            unsafe { CoTaskMemFree(Some(pidl.cast())) };
            if !ok {
                continue;
            }
            let len = path_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(path_buf.len());
            if len == 0 {
                continue;
            }
            let candidate = PathBuf::from(OsString::from_wide(&path_buf[..len]));
            if view_matches_hit {
                // Exact Win11 multi-tab active tab match.
                return Some(candidate);
            }
            if fallback_match.is_none() {
                fallback_match = Some(candidate);
            }
        }
        fallback_match
    }

    pub(super) fn resolve_cursor_target_dir(nx: f32, ny: f32) -> Option<(PathBuf, DropTargetKind)> {
        let pt = normalized_to_virtual_screen_point(nx, ny);
        let hit_hwnd = unsafe { WindowFromPoint(pt) };
        if hit_hwnd.0.is_null() {
            return None;
        }
        let root_hwnd = unsafe { GetAncestor(hit_hwnd, GA_ROOT) };
        let root = if root_hwnd.0.is_null() {
            hit_hwnd
        } else {
            root_hwnd
        };

        if is_desktop_window(hit_hwnd, root) {
            return known_desktop_dir().map(|dir| (dir, DropTargetKind::Desktop));
        }

        let root_class = window_class_name(root);
        if matches!(root_class.as_str(), "CabinetWClass" | "ExploreWClass") {
            if let Some(dir) = resolve_explorer_folder(hit_hwnd, root) {
                return Some((dir, DropTargetKind::ExplorerFolder));
            }
        }
        None
    }

    pub(super) fn notify_shell_item_created(path: &Path, is_dir: bool) {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let event = if is_dir { SHCNE_MKDIR } else { SHCNE_CREATE };
        unsafe {
            SHChangeNotify(
                event,
                SHCNF_PATHW | SHCNF_FLUSH,
                Some(wide.as_ptr().cast()),
                None,
            );
        }
    }

    pub(super) fn place_paths_on_clipboard_hdrop(paths: &[PathBuf]) -> bool {
        let mut wide_list: Vec<u16> = Vec::new();
        for p in paths {
            wide_list.extend(p.as_os_str().encode_wide());
            wide_list.push(0);
        }
        wide_list.push(0); // double-NUL terminator

        let header_size = std::mem::size_of::<DROPFILES>();
        let payload_bytes = wide_list.len() * std::mem::size_of::<u16>();
        let total_bytes = header_size + payload_bytes;

        unsafe {
            let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, total_bytes) else {
                return false;
            };
            let ptr = GlobalLock(hmem);
            if ptr.is_null() {
                let _ = GlobalFree(Some(hmem));
                return false;
            }
            let dropfiles = DROPFILES {
                pFiles: header_size as u32,
                pt: POINT::default(),
                fNC: BOOL(0),
                fWide: BOOL(1),
            };
            std::ptr::copy_nonoverlapping(
                (&dropfiles as *const DROPFILES).cast::<u8>(),
                ptr.cast::<u8>(),
                header_size,
            );
            std::ptr::copy_nonoverlapping(
                wide_list.as_ptr().cast::<u8>(),
                ptr.cast::<u8>().add(header_size),
                payload_bytes,
            );
            let _ = GlobalUnlock(hmem);

            if OpenClipboard(None).is_err() {
                let _ = GlobalFree(Some(hmem));
                return false;
            }
            let _ = EmptyClipboard();
            let ok = SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(hmem.0))).is_ok();
            let _ = CloseClipboard();
            if !ok {
                let _ = GlobalFree(Some(hmem));
            }
            ok
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_extension_v2_round_trips_and_validates_coords() {
        let id = [0x5A; 16];
        let ext = DropExtensionV2::for_drop(0.25, 0.75, id);
        assert!(ext.has_valid_coords());
        let bytes = ext.encode();
        assert_eq!(bytes.len(), V2_EXTENSION_BYTES);
        let decoded = DropExtensionV2::decode(&bytes).unwrap();
        assert_eq!(decoded, ext);

        let inbox = DropExtensionV2::inbox_default(id);
        assert!(!inbox.has_valid_coords());
        assert_eq!(DropExtensionV2::decode(&inbox.encode()).unwrap(), inbox);

        let nan_ext = DropExtensionV2 {
            drop_nx: f32::NAN,
            drop_ny: 0.5,
            flags: DROP_FLAG_RESOLVE_CURSOR_DIR,
            transfer_id: id,
        };
        assert!(!nan_ext.has_valid_coords());
    }

    #[test]
    fn resolve_drop_target_without_cursor_flag_uses_inbox() {
        let inbox = PathBuf::from("C:\\Users\\Test\\Downloads\\PiuLink");
        let ext = DropExtensionV2::inbox_default([1; 16]);
        let resolved = resolve_drop_target(&ext, &inbox);
        assert_eq!(resolved.directory, inbox);
        assert_eq!(resolved.kind, DropTargetKind::Inbox);
        assert!(!resolved.set_clipboard);
    }

    #[test]
    fn transfer_ack_meta_v2_serializes_camel_case() {
        let meta = TransferAckMetaV2 {
            resolved_dir: "C:\\Users\\Test\\Desktop".into(),
            target_kind: DropTargetKind::Desktop.as_str().into(),
            file_name: "demo.txt".into(),
        };
        let json = serde_json::to_string(&meta).unwrap();
        assert!(json.contains("\"resolvedDir\""));
        assert!(json.contains("\"targetKind\":\"desktop\""));
        assert!(json.contains("\"fileName\":\"demo.txt\""));
    }
}
