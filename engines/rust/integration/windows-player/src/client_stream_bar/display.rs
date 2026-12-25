use std::{
    ffi::c_char,
    slice,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

#[cfg(windows)]
pub(super) use crate::windows_bridge_policy::display_menu_payload;
#[cfg(not(windows))]
pub(super) fn display_menu_payload(line: &[u8]) -> Option<&[u8]> {
    let text = std::str::from_utf8(line).ok()?.trim();
    if !text.starts_with('{') || !text.ends_with('}') {
        return None;
    }
    if !text.contains("\"command\":\"displayMenuSnapshot\"")
        || !text.contains("\"protocolVersion\":1")
    {
        return None;
    }
    let marker = "\"data\":\"";
    let start = text.find(marker)? + marker.len();
    let rest = &text.as_bytes()[start..];
    let end = rest.iter().position(|&b| b == b'"')?;
    let data = &rest[..end];
    (data.len() <= 55_000).then_some(data)
}

use super::{
    controls::CONTROL_STATE,
    theme::{
        push_hot_apply_toast, DISPLAY_APPLIED, DISPLAY_FAILED, DISPLAY_PENDING,
        FIRST_DISPLAY_TOKEN, FRAME_RATES, MAX_DISPLAY_ITEMS, MAX_DISPLAY_TITLE_BYTES,
        REFRESH_DISPLAY_MENU, SIZE_EDGES,
    },
};

const DISPLAY_PENDING_TIMEOUT: Duration = Duration::from_secs(10);

static DISPLAY_REVISION: AtomicU64 = AtomicU64::new(1);

fn bump_display_revision() {
    DISPLAY_REVISION.fetch_add(1, Ordering::Release);
}

pub(crate) fn display_state_revision() -> u64 {
    DISPLAY_REVISION.load(Ordering::Acquire)
}

#[cfg(test)]
pub(crate) static DISPLAY_TEST_LOCK: Mutex<()> = Mutex::new(());

#[derive(Default)]
struct DisplayState {
    request: i32,
    pending_target: i32,
    pending_capture_idx: Option<usize>,
    status: i32,
    pending_since: Option<Instant>,
}

impl DisplayState {
    fn expire_stale_pending(&mut self) {
        if self.status == DISPLAY_PENDING
            && self
                .pending_since
                .is_some_and(|since| since.elapsed() >= DISPLAY_PENDING_TIMEOUT)
        {
            self.status = DISPLAY_FAILED;
            self.pending_target = 0;
            self.pending_capture_idx = None;
            self.pending_since = None;
            bump_display_revision();
        }
    }
}

static DISPLAY_STATE: Mutex<DisplayState> = Mutex::new(DisplayState {
    request: 0,
    pending_target: 0,
    pending_capture_idx: None,
    status: 0,
    pending_since: None,
});
pub(super) static DISPLAY_ITEMS: Mutex<Vec<DisplayItem>> = Mutex::new(Vec::new());

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DisplayItem {
    pub token: i32,
    pub desktop: bool,
    pub current: bool,
    pub title: String,
}

pub(crate) fn display_items_snapshot() -> Vec<DisplayItem> {
    DISPLAY_ITEMS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

pub(crate) fn capture_display_items() -> Vec<DisplayItem> {
    DISPLAY_ITEMS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .iter()
        .filter(|item| !item.desktop)
        .cloned()
        .collect()
}

pub(crate) fn pending_capture_target() -> Option<(Option<usize>, i32)> {
    let mut state = DISPLAY_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    state.expire_stale_pending();
    (state.status == DISPLAY_PENDING && state.pending_target >= FIRST_DISPLAY_TOKEN)
        .then_some((state.pending_capture_idx, state.pending_target))
}

#[cfg(test)]
pub(crate) fn set_display_items_for_test(items: Vec<DisplayItem>) {
    *DISPLAY_ITEMS
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = items;
    bump_display_revision();
}

pub(super) fn parse_display_items(payload: &[u8]) -> Option<Vec<DisplayItem>> {
    let mut items = Vec::new();
    if payload.is_empty() {
        return Some(items);
    }
    for row in std::str::from_utf8(payload).ok()?.split(';') {
        let [token, kind, current, title] = row.split(',').collect::<Vec<_>>().try_into().ok()?;
        let token: i32 = token.parse().ok()?;
        if token < FIRST_DISPLAY_TOKEN
            || items.len() >= MAX_DISPLAY_ITEMS
            || items.iter().any(|item: &DisplayItem| item.token == token)
            || title.is_empty()
            || title.len() > MAX_DISPLAY_TITLE_BYTES * 2
            || title.len() % 2 != 0
            || !title.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return None;
        }
        let bytes = (0..title.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&title[index..index + 2], 16).ok())
            .collect::<Option<Vec<_>>>()?;
        let title = String::from_utf8(bytes).ok()?;
        if title.trim().is_empty() || title.chars().any(char::is_control) {
            return None;
        }
        items.push(DisplayItem {
            token,
            desktop: match kind {
                "1" => false,
                "2" => true,
                _ => return None,
            },
            current: match current {
                "0" => false,
                "1" => true,
                _ => return None,
            },
            title,
        });
    }
    Some(items)
}

#[no_mangle]
pub extern "C" fn pl_client_stream_display_reset() {
    let mut state = DISPLAY_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    state.request = 0;
    state.pending_target = 0;
    state.pending_capture_idx = None;
    state.status = 0;
    state.pending_since = None;
    drop(state);
    DISPLAY_ITEMS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clear();
    bump_display_revision();
}

/// Installs one complete snapshot from the owner of the local engine pipe.
/// `data` must point to a readable buffer of `len` bytes for this call.
#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_display_menu_update(data: *const u8, len: usize) -> bool {
    if data.is_null() || len == 0 || len > 65_536 {
        return false;
    }
    let Some(items) =
        display_menu_payload(slice::from_raw_parts(data, len)).and_then(parse_display_items)
    else {
        return false;
    };
    *DISPLAY_ITEMS
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = items;
    bump_display_revision();
    true
}

#[no_mangle]
pub extern "C" fn pl_client_stream_display_queue(value: i32) {
    if SIZE_EDGES.iter().any(|&edge| value == -edge)
        || FRAME_RATES.contains(&value)
        || value == REFRESH_DISPLAY_MENU
        || value >= FIRST_DISPLAY_TOKEN
    {
        let capture_idx = (value >= FIRST_DISPLAY_TOKEN).then(|| {
            DISPLAY_ITEMS
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .iter()
                .filter(|item| !item.desktop)
                .position(|item| item.token == value)
        }).flatten();
        // Hold the state lock across status and request updates so no reader can
        // observe DISPLAY_PENDING without the corresponding request value.
        let mut state = DISPLAY_STATE
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.expire_stale_pending();
        if state.status != DISPLAY_PENDING {
            state.status = DISPLAY_PENDING;
            state.request = value;
            state.pending_target = value;
            state.pending_capture_idx = capture_idx;
            state.pending_since = Some(Instant::now());
            bump_display_revision();
        }
    }
}

#[no_mangle]
pub extern "C" fn pl_client_stream_display_take() -> i32 {
    let mut state = DISPLAY_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    std::mem::replace(&mut state.request, 0)
}

#[no_mangle]
pub extern "C" fn pl_client_stream_display_finish(applied: bool) -> bool {
    let (changed, was_refresh) = {
        let mut state = DISPLAY_STATE
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if state.status == DISPLAY_PENDING {
            let was_refresh = state.pending_target == REFRESH_DISPLAY_MENU;
            state.status = if was_refresh {
                0
            } else if applied {
                DISPLAY_APPLIED
            } else {
                DISPLAY_FAILED
            };
            state.pending_target = 0;
            state.pending_capture_idx = None;
            state.pending_since = None;
            bump_display_revision();
            (true, was_refresh)
        } else {
            (false, false)
        }
    };
    if changed && !was_refresh {
        let chinese = CONTROL_STATE
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .chinese;
        push_hot_apply_toast(match (applied, chinese) {
            (true, true) => "已无中断热切换显示设置",
            (true, false) => "Display settings hot-applied",
            (false, true) => "主机未确认显示设置变更",
            (false, false) => "Host could not confirm display change",
        });
    }
    changed
}

#[no_mangle]
pub extern "C" fn pl_client_stream_display_status() -> i32 {
    let mut state = DISPLAY_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    state.expire_stale_pending();
    state.status
}

#[no_mangle]
pub extern "C" fn pl_client_stream_display_item_count() -> usize {
    DISPLAY_ITEMS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .len()
}

/// Copies a display item at `index` into caller-provided buffers.
/// Returns false if `index` is out of bounds.
#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_display_item_get(
    index: usize,
    token_out: *mut i32,
    desktop_out: *mut bool,
    current_out: *mut bool,
    title_buf: *mut c_char,
    title_buf_len: usize,
) -> bool {
    let items = DISPLAY_ITEMS
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let Some(item) = items.get(index) else {
        return false;
    };
    if !token_out.is_null() {
        *token_out = item.token;
    }
    if !desktop_out.is_null() {
        *desktop_out = item.desktop;
    }
    if !current_out.is_null() {
        *current_out = item.current;
    }
    if !title_buf.is_null() && title_buf_len > 0 {
        let bytes = item.title.as_bytes();
        let copy_len = bytes.len().min(title_buf_len - 1);
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), title_buf.cast::<u8>(), copy_len);
        *title_buf.add(copy_len) = 0;
    }
    true
}
