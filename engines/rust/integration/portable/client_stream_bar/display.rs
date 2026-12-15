use super::{
    DISPLAY_APPLIED, DISPLAY_FAILED, DISPLAY_PENDING, FIRST_DISPLAY_TOKEN, FRAME_RATES,
    REFRESH_DISPLAY_MENU, SIZE_EDGES,
};
use crate::windows_bridge_policy::display_menu_payload;
use std::{
    ffi::c_char,
    slice,
    sync::atomic::{
        AtomicI32,
        Ordering::{AcqRel, Acquire, Relaxed, Release},
    },
    sync::Mutex,
};

const MAX_DISPLAY_ITEMS: usize = 128;
const MAX_DISPLAY_TITLE_BYTES: usize = 160;
static DISPLAY_REQUEST: AtomicI32 = AtomicI32::new(0);
pub(super) static DISPLAY_STATUS: AtomicI32 = AtomicI32::new(0);
static DISPLAY_LOCK: Mutex<()> = Mutex::new(());
pub(super) static DISPLAY_ITEMS: Mutex<Vec<DisplayItem>> = Mutex::new(Vec::new());

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct DisplayItem {
    pub(super) token: i32,
    pub(super) desktop: bool,
    pub(super) current: bool,
    pub(super) title: String,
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
    let _guard = DISPLAY_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    DISPLAY_REQUEST.store(0, Release);
    DISPLAY_STATUS.store(0, Release);
    DISPLAY_ITEMS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clear();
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
    true
}

#[no_mangle]
pub extern "C" fn pl_client_stream_display_queue(value: i32) {
    if SIZE_EDGES.iter().any(|&edge| value == -edge)
        || FRAME_RATES.contains(&value)
        || value == REFRESH_DISPLAY_MENU
        || value >= FIRST_DISPLAY_TOKEN
    {
        let _guard = DISPLAY_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if DISPLAY_STATUS.load(Acquire) != DISPLAY_PENDING {
            // Write the payload before publishing DISPLAY_PENDING to prevent ARM64 reordering.
            DISPLAY_REQUEST.store(value, Release);
            DISPLAY_STATUS.store(DISPLAY_PENDING, Release);
        }
    }
}

#[no_mangle]
pub extern "C" fn pl_client_stream_display_take() -> i32 {
    let _guard = DISPLAY_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    DISPLAY_REQUEST.swap(0, AcqRel)
}

#[no_mangle]
pub extern "C" fn pl_client_stream_display_finish(applied: bool) -> bool {
    let _guard = DISPLAY_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    DISPLAY_STATUS
        .compare_exchange(
            DISPLAY_PENDING,
            if applied {
                DISPLAY_APPLIED
            } else {
                DISPLAY_FAILED
            },
            AcqRel,
            Acquire,
        )
        .is_ok()
}

#[no_mangle]
pub extern "C" fn pl_client_stream_display_status() -> i32 {
    DISPLAY_STATUS.load(Relaxed)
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
        let mut copy_len = bytes.len().min(title_buf_len - 1);
        while copy_len > 0 && !item.title.is_char_boundary(copy_len) {
            copy_len -= 1;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), title_buf.cast::<u8>(), copy_len);
        *title_buf.add(copy_len) = 0;
    }
    true
}
