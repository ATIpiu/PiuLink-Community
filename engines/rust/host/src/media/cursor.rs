use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, MutexGuard,
};
use std::time::{Duration, Instant};

struct Visibility {
    manual_visible: bool,
    sessions: usize,
    next_id: u64,
    hidden_by: Option<u64>,
}

static VISIBILITY: Mutex<Visibility> = Mutex::new(Visibility {
    manual_visible: true,
    sessions: 0,
    next_id: 0,
    hidden_by: None,
});

fn state() -> MutexGuard<'static, Visibility> {
    VISIBILITY.lock().unwrap_or_else(|error| error.into_inner())
}

impl Visibility {
    fn visible(&self) -> bool {
        self.manual_visible && self.hidden_by.is_none()
    }

    fn begin(&mut self) -> u64 {
        self.sessions += 1;
        // Concurrent streams may share the same capture. Restore its cursor
        // when a second stream starts and notify the previous owner.
        if self.sessions > 1 {
            self.hidden_by = None;
        }
        self.next_id += 1;
        self.next_id
    }

    fn release(&mut self, id: u64) {
        if self.hidden_by == Some(id) {
            self.hidden_by = None;
        }
    }

    fn request(&mut self, id: u64, hidden: bool) -> u32 {
        if !hidden {
            self.release(id);
            return 2;
        }
        if self.sessions != 1 {
            return 0;
        }
        self.hidden_by = Some(id);
        1
    }

    fn finish(&mut self, id: u64) {
        self.release(id);
        self.sessions -= 1;
    }
}

pub(super) fn visible() -> bool {
    state().visible()
}

pub(super) fn toggle_manually() -> bool {
    let mut state = state();
    state.manual_visible = !state.visible();
    state.hidden_by = None;
    state.manual_visible
}

/// Standard remote cursor shape IDs transmitted to clients over control extension `op = 5`.
pub(super) const SHAPE_ARROW: u32 = 0;
pub(super) const SHAPE_IBEAM: u32 = 1;
pub(super) const SHAPE_HAND: u32 = 2;
pub(super) const SHAPE_SIZE_NS: u32 = 3;
pub(super) const SHAPE_SIZE_WE: u32 = 4;
pub(super) const SHAPE_SIZE_NWSE: u32 = 5;
pub(super) const SHAPE_SIZE_NESW: u32 = 6;
pub(super) const SHAPE_SIZE_ALL: u32 = 7;
pub(super) const SHAPE_WAIT: u32 = 8;
pub(super) const SHAPE_APP_STARTING: u32 = 9;
pub(super) const SHAPE_CROSS: u32 = 10;
pub(super) const SHAPE_NO: u32 = 11;
pub(super) const SHAPE_HELP: u32 = 12;
pub(super) const SHAPE_HIDDEN: u32 = 13;
pub(super) const SHAPE_RELATIVE_LOCK: u32 = 14;

/// Tracks sustained mouse motion while the host OS cursor remains hidden.
///
/// Why this is needed for borderless-fullscreen 3D games (e.g., Wuthering Waves / 鸣潮):
/// - On a single-monitor or virtual-display (VDD) host, a borderless-fullscreen game calls
///   `ClipCursor` with the full monitor bounds `(0, 0, vw, vh)`, so `cw < vw || ch < vh` is false,
///   and some engines re-center via `SetCursorPos` without shrinking `ClipCursor`.
/// - Conversely, Windows `SPI_GETMOUSEVANISH` ("hide pointer while typing") and fullscreen video
///   players hide the cursor while idle, but restore `CURSOR_SHOWING` within 1-25 ms of mouse motion.
/// - Confirming `>= 2` motion packets spanning `>= 40 ms` while the cursor stays hidden upgrades
///   `SHAPE_HIDDEN` (13) to `SHAPE_RELATIVE_LOCK` (14) deterministically for 3D games without
///   false-locking office typing or fullscreen video playback.
#[derive(Clone, Copy, Default)]
struct HiddenMotionTracker {
    started_at: Option<Instant>,
    last_at: Option<Instant>,
    events: u8,
    confirmed: bool,
}

impl HiddenMotionTracker {
    const CONFIRM_WINDOW: Duration = Duration::from_millis(40);
    const MAX_GAP: Duration = Duration::from_millis(500);

    fn record_move(&mut self, now: Instant) -> bool {
        if let Some(prev) = self.last_at {
            if now.saturating_duration_since(prev) > Self::MAX_GAP {
                *self = Self::default();
            }
        }
        let start = *self.started_at.get_or_insert(now);
        self.last_at = Some(now);
        self.events = self.events.saturating_add(1);
        if self.events >= 2 && now.saturating_duration_since(start) >= Self::CONFIRM_WINDOW {
            self.confirmed = true;
        }
        self.confirmed
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

static HAS_HIDDEN_MOTION: AtomicBool = AtomicBool::new(false);
static CONFIRMED_HIDDEN_LOCK: AtomicBool = AtomicBool::new(false);
static HIDDEN_MOTION: Mutex<HiddenMotionTracker> = Mutex::new(HiddenMotionTracker {
    started_at: None,
    last_at: None,
    events: 0,
    confirmed: false,
});

pub(crate) fn note_hidden_cursor_motion() {
    HAS_HIDDEN_MOTION.store(true, Ordering::Release);
    let mut tracker = HIDDEN_MOTION
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if tracker.record_move(Instant::now()) {
        CONFIRMED_HIDDEN_LOCK.store(true, Ordering::Release);
    }
}

fn clear_hidden_cursor_motion() {
    if HAS_HIDDEN_MOTION.swap(false, Ordering::AcqRel) {
        CONFIRMED_HIDDEN_LOCK.store(false, Ordering::Release);
        HIDDEN_MOTION
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .reset();
    }
}

#[cfg(windows)]
fn with_per_monitor_dpi<T>(f: impl FnOnce() -> T) -> T {
    use windows_sys::Win32::UI::HiDpi::{
        SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    unsafe {
        let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let result = f();
        if !previous.is_null() {
            SetThreadDpiAwarenessContext(previous);
        }
        result
    }
}

#[cfg(windows)]
fn has_shrunk_clip_cursor() -> bool {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClipCursor, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };
    let mut clip = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    if unsafe { GetClipCursor(&mut clip) } == 0 {
        return false;
    }
    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if vw <= 0 || vh <= 0 {
        return false;
    }
    let cw = clip.right - clip.left;
    let ch = clip.bottom - clip.top;
    clip.left > vx || clip.top > vy || cw < vw || ch < vh
}

#[cfg(windows)]
fn standard_cursor_table() -> &'static [(usize, u32); 13] {
    use std::sync::OnceLock;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        LoadCursorW, IDC_APPSTARTING, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_HELP, IDC_IBEAM, IDC_NO,
        IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IDC_WAIT,
    };
    static STANDARD_CURSORS: OnceLock<[(usize, u32); 13]> = OnceLock::new();
    STANDARD_CURSORS.get_or_init(|| unsafe {
        [
            (LoadCursorW(std::ptr::null_mut(), IDC_ARROW) as usize, SHAPE_ARROW),
            (LoadCursorW(std::ptr::null_mut(), IDC_IBEAM) as usize, SHAPE_IBEAM),
            (LoadCursorW(std::ptr::null_mut(), IDC_HAND) as usize, SHAPE_HAND),
            (LoadCursorW(std::ptr::null_mut(), IDC_SIZENS) as usize, SHAPE_SIZE_NS),
            (LoadCursorW(std::ptr::null_mut(), IDC_SIZEWE) as usize, SHAPE_SIZE_WE),
            (LoadCursorW(std::ptr::null_mut(), IDC_SIZENWSE) as usize, SHAPE_SIZE_NWSE),
            (LoadCursorW(std::ptr::null_mut(), IDC_SIZENESW) as usize, SHAPE_SIZE_NESW),
            (LoadCursorW(std::ptr::null_mut(), IDC_SIZEALL) as usize, SHAPE_SIZE_ALL),
            (LoadCursorW(std::ptr::null_mut(), IDC_WAIT) as usize, SHAPE_WAIT),
            (LoadCursorW(std::ptr::null_mut(), IDC_APPSTARTING) as usize, SHAPE_APP_STARTING),
            (LoadCursorW(std::ptr::null_mut(), IDC_CROSS) as usize, SHAPE_CROSS),
            (LoadCursorW(std::ptr::null_mut(), IDC_NO) as usize, SHAPE_NO),
            (LoadCursorW(std::ptr::null_mut(), IDC_HELP) as usize, SHAPE_HELP),
        ]
    })
}

/// Detects custom 100% transparent blank `HCURSOR` handles used by SDL2/GLFW/Unity/CEF games
/// to hide the mouse without decrementing `ShowCursor(FALSE)`. Cached per handle so GDI probing
/// runs at most once per unique cursor handle.
#[cfg(windows)]
fn is_blank_custom_cursor(handle: usize) -> bool {
    static CACHE: Mutex<([(usize, bool); 8], usize)> = Mutex::new(([(0, false); 8], 0));
    if handle == 0 {
        return true;
    }
    {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        for &(cached_handle, is_blank) in &cache.0 {
            if cached_handle == handle {
                return is_blank;
            }
        }
    }
    let is_blank = probe_blank_cursor_gdi(handle);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let slot = cache.1 % cache.0.len();
    cache.0[slot] = (handle, is_blank);
    cache.1 = cache.1.wrapping_add(1);
    is_blank
}

#[cfg(windows)]
fn probe_blank_cursor_gdi(handle: usize) -> bool {
    use std::mem::size_of;
    use windows::Win32::{
        Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
        },
        UI::WindowsAndMessaging::{DrawIcon, GetIconInfo, HICON, ICONINFO},
    };
    const PROBE_SIDE: i32 = 96;
    let icon = HICON(handle as *mut core::ffi::c_void);
    unsafe {
        let mut icon_info = ICONINFO::default();
        if GetIconInfo(icon, &mut icon_info).is_err() {
            return false;
        }
        for bmp in [icon_info.hbmColor, icon_info.hbmMask] {
            if !bmp.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(bmp.0));
            }
        }
        let mem_dc = CreateCompatibleDC(None);
        if mem_dc.is_invalid() {
            return false;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: PROBE_SIDE,
                biHeight: -PROBE_SIDE,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(mem_dc);
            return false;
        };
        if dib.is_invalid() || bits.is_null() {
            if !dib.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(dib.0));
            }
            let _ = DeleteDC(mem_dc);
            return false;
        }
        let old = SelectObject(mem_dc, HGDIOBJ(dib.0));
        let pixels =
            std::slice::from_raw_parts_mut(bits.cast::<u32>(), (PROBE_SIDE * PROBE_SIDE) as usize);

        // Differential black/white render check: any opaque, alpha-blended, or XOR-inverted
        // cursor pixel alters at least one of the two surfaces.
        pixels.fill(0x0000_0000);
        let ok_black = DrawIcon(mem_dc, 0, 0, icon).is_ok();
        let unchanged_on_black =
            ok_black && pixels.iter().all(|&px| (px & 0x00FF_FFFF) == 0x0000_0000);

        let unchanged_on_white = if unchanged_on_black {
            pixels.fill(0x00FF_FFFF);
            let ok_white = DrawIcon(mem_dc, 0, 0, icon).is_ok();
            ok_white && pixels.iter().all(|&px| (px & 0x00FF_FFFF) == 0x00FF_FFFF)
        } else {
            false
        };

        if !old.is_invalid() {
            let _ = SelectObject(mem_dc, old);
        }
        let _ = DeleteObject(HGDIOBJ(dib.0));
        let _ = DeleteDC(mem_dc);
        unchanged_on_black && unchanged_on_white
    }
}

/// Fast predicate used by Host input injection to detect when an active application/game
/// has hidden the cursor so absolute mouse coordinates must not teleport the 3D camera.
#[cfg(windows)]
pub(crate) fn is_cursor_hidden_for_game() -> bool {
    with_per_monitor_dpi(|| {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetCursorInfo, GetForegroundWindow, GetSystemMetrics, CURSORINFO, CURSOR_SHOWING,
            SM_MOUSEPRESENT,
        };
        if unsafe { GetForegroundWindow() }.is_null() {
            return false;
        }
        let mut info = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            flags: 0,
            hCursor: std::ptr::null_mut(),
            ptScreenPos: windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
        };
        if unsafe { GetCursorInfo(&mut info) } == 0 {
            return false;
        }
        if (info.flags & CURSOR_SHOWING) == 0 {
            // On headless hosts with no physical mouse (`SM_MOUSEPRESENT == 0`), Windows leaves
            // `CURSOR_SHOWING` unset even on the desktop; require an active clip rect there.
            let hidden =
                unsafe { GetSystemMetrics(SM_MOUSEPRESENT) } != 0 || has_shrunk_clip_cursor();
            if !hidden {
                clear_hidden_cursor_motion();
            }
            return hidden;
        }
        let handle = info.hCursor as usize;
        if handle == 0 {
            return true;
        }
        for &(std_handle, _) in standard_cursor_table() {
            if std_handle != 0 && std_handle == handle {
                clear_hidden_cursor_motion();
                return false;
            }
        }
        if is_blank_custom_cursor(handle) {
            return true;
        }
        clear_hidden_cursor_motion();
        false
    })
}

#[cfg(not(windows))]
pub(crate) fn is_cursor_hidden_for_game() -> bool {
    false
}

#[cfg(windows)]
pub(super) fn current_shape() -> u32 {
    with_per_monitor_dpi(|| {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetCursorInfo, GetSystemMetrics, CURSORINFO, CURSOR_SHOWING, SM_MOUSEPRESENT,
        };

        let table = standard_cursor_table();
        let mut info = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            flags: 0,
            hCursor: std::ptr::null_mut(),
            ptScreenPos: windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
        };
        if unsafe { GetCursorInfo(&mut info) } == 0 {
            return SHAPE_ARROW;
        }
        let shrunk_clip = has_shrunk_clip_cursor();
        let hidden_by_flag = (info.flags & CURSOR_SHOWING) == 0
            && (unsafe { GetSystemMetrics(SM_MOUSEPRESENT) } != 0 || shrunk_clip);

        if hidden_by_flag {
            if shrunk_clip || CONFIRMED_HIDDEN_LOCK.load(Ordering::Acquire) {
                return SHAPE_RELATIVE_LOCK;
            }
            return SHAPE_HIDDEN;
        }

        if (info.flags & CURSOR_SHOWING) == 0 {
            clear_hidden_cursor_motion();
            return SHAPE_ARROW;
        }

        let handle = info.hCursor as usize;
        if handle == 0 {
            if shrunk_clip || CONFIRMED_HIDDEN_LOCK.load(Ordering::Acquire) {
                return SHAPE_RELATIVE_LOCK;
            }
            return SHAPE_HIDDEN;
        }
        for &(std_handle, shape) in table {
            if std_handle != 0 && std_handle == handle {
                clear_hidden_cursor_motion();
                return shape;
            }
        }
        if is_blank_custom_cursor(handle) {
            if shrunk_clip || CONFIRMED_HIDDEN_LOCK.load(Ordering::Acquire) {
                return SHAPE_RELATIVE_LOCK;
            }
            return SHAPE_HIDDEN;
        }
        clear_hidden_cursor_motion();
        SHAPE_ARROW
    })
}

#[cfg(not(windows))]
pub(super) fn current_shape() -> u32 {
    SHAPE_ARROW
}

pub(super) struct Session {
    id: u64,
    hidden_operation: Option<u32>,
}

impl Session {
    pub(super) fn begin() -> Self {
        Self {
            id: state().begin(),
            hidden_operation: None,
        }
    }

    pub(super) fn request(&mut self, operation: u32, hidden: bool) -> u32 {
        let ack = state().request(self.id, hidden);
        self.hidden_operation = (ack == 1).then_some(operation);
        ack
    }

    pub(super) fn take_revoked(&mut self) -> Option<u32> {
        if self.hidden_operation.is_some() && state().hidden_by != Some(self.id) {
            self.hidden_operation.take()
        } else {
            None
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        state().finish(self.id);
    }
}

#[cfg(test)]
mod tests {
    use super::Visibility;

    #[test]
    fn sustained_hidden_motion_upgrades_to_relative_lock_and_resets_cleanly() {
        let mut tracker = super::HiddenMotionTracker::default();
        let t0 = std::time::Instant::now();
        assert!(!tracker.record_move(t0));
        assert!(!tracker.record_move(t0 + std::time::Duration::from_millis(20)));
        assert!(tracker.record_move(t0 + std::time::Duration::from_millis(45)));
        tracker.reset();
        assert!(!tracker.confirmed);
        assert!(!tracker.record_move(t0 + std::time::Duration::from_millis(100)));
    }

    #[test]
    fn single_client_can_hide_and_restore_but_shared_capture_stays_visible() {
        let mut state = Visibility {
            manual_visible: true,
            sessions: 0,
            next_id: 0,
            hidden_by: None,
        };
        let first = state.begin();
        assert_eq!(state.request(first, true), 1);
        assert!(!state.visible());

        let second = state.begin();
        assert!(state.visible());
        assert_eq!(state.hidden_by, None);
        assert_eq!(state.request(first, true), 0);
        state.finish(second);
        assert!(state.visible());

        assert_eq!(state.request(first, true), 1);
        assert_eq!(state.request(first, false), 2);
        assert!(state.visible());
        assert_eq!(state.request(first, true), 1);
        state.finish(first);
        assert!(state.visible());
    }
}
