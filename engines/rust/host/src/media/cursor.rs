use std::sync::{Mutex, MutexGuard};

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

#[cfg(windows)]
pub(super) fn current_shape() -> u32 {
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClipCursor, GetCursorInfo, GetSystemMetrics, LoadCursorW, CURSORINFO, CURSOR_SHOWING,
        IDC_APPSTARTING, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_HELP, IDC_IBEAM, IDC_NO, IDC_SIZEALL,
        IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IDC_WAIT, SM_CXVIRTUALSCREEN,
        SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };

    static STANDARD_CURSORS: OnceLock<[(usize, u32); 13]> = OnceLock::new();
    let table = STANDARD_CURSORS.get_or_init(|| unsafe {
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
    });

    let mut info = CURSORINFO {
        cbSize: std::mem::size_of::<CURSORINFO>() as u32,
        flags: 0,
        hCursor: std::ptr::null_mut(),
        ptScreenPos: windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
    };
    if unsafe { GetCursorInfo(&mut info) } == 0 {
        return SHAPE_ARROW;
    }
    if (info.flags & CURSOR_SHOWING) == 0 {
        let mut clip = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if unsafe { GetClipCursor(&mut clip) } != 0 {
            let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
            let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
            let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
            let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
            if vw > 0 && vh > 0 {
                let cw = clip.right - clip.left;
                let ch = clip.bottom - clip.top;
                if clip.left > vx || clip.top > vy || cw < vw || ch < vh {
                    return SHAPE_RELATIVE_LOCK;
                }
            }
        }
        return SHAPE_HIDDEN;
    }
    let handle = info.hCursor as usize;
    if handle == 0 {
        return SHAPE_ARROW;
    }
    for &(std_handle, shape) in table {
        if std_handle != 0 && std_handle == handle {
            return shape;
        }
    }
    SHAPE_ARROW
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
