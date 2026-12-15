use std::{
    ffi::{c_char, CStr},
    slice,
    sync::Mutex,
};

use super::theme::{push_hot_apply_toast, BITRATES};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct BitrateState {
    pub ceiling_kbps: i32,
    pub requested_kbps: i32,
    pub applied_kbps: i32,
    pub can_restore_auto: bool,
    pub auto_active: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct ControlState {
    pub chinese: bool,
    pub fullscreen: bool,
    pub stats: bool,
    pub muted: bool,
    pub local_cursor: bool,
    pub local_cursor_available: bool,
    pub compact: bool,
    pub live_display: bool,
    pub disconnect_requested: bool,
    pub mic_state: i32,
}

static BITRATE_STATE: Mutex<BitrateState> = Mutex::new(BitrateState {
    ceiling_kbps: 0,
    requested_kbps: 0,
    applied_kbps: 0,
    can_restore_auto: false,
    auto_active: false,
});

pub(super) static CONTROL_STATE: Mutex<ControlState> = Mutex::new(ControlState {
    chinese: true,
    fullscreen: false,
    stats: false,
    muted: false,
    local_cursor: false,
    local_cursor_available: true,
    compact: false,
    live_display: false,
    disconnect_requested: false,
    mic_state: 0,
});

static MIC_DETAIL: Mutex<String> = Mutex::new(String::new());

#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_bitrate_presets(
    out_kbps: *mut i32,
    max_count: usize,
) -> usize {
    if !out_kbps.is_null() && max_count > 0 {
        let count = BITRATES.len().min(max_count);
        slice::from_raw_parts_mut(out_kbps, count).copy_from_slice(&BITRATES[..count]);
    }
    BITRATES.len()
}

#[no_mangle]
pub extern "C" fn pl_client_stream_bitrate_reset(
    ceiling_kbps: i32,
    can_restore_auto: bool,
    auto_active: bool,
    applied_kbps: i32,
) {
    let mut state = BITRATE_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    *state = BitrateState {
        ceiling_kbps: ceiling_kbps.max(0),
        requested_kbps: 0,
        applied_kbps: applied_kbps.max(0),
        can_restore_auto,
        auto_active,
    };
}

#[no_mangle]
pub extern "C" fn pl_client_stream_bitrate_set_ceiling(
    ceiling_kbps: i32,
    can_restore_auto: bool,
) {
    let mut state = BITRATE_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    state.ceiling_kbps = ceiling_kbps.max(0);
    state.can_restore_auto = can_restore_auto;
}

#[no_mangle]
pub extern "C" fn pl_client_stream_bitrate_request(kbps: i32) -> bool {
    let mut state = BITRATE_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if kbps == 0 {
        if !state.can_restore_auto {
            return false;
        }
        state.requested_kbps = 0;
        state.auto_active = true;
        return true;
    }
    let target = if kbps == -1 {
        state.ceiling_kbps
    } else {
        kbps
    };
    if state.ceiling_kbps < 500 || !(500..=state.ceiling_kbps).contains(&target) {
        return false;
    }
    state.requested_kbps = target;
    state.auto_active = false;
    true
}

#[no_mangle]
pub extern "C" fn pl_client_stream_bitrate_confirm(
    applied_kbps: i32,
    auto_active: bool,
    ok: bool,
) -> bool {
    let mut state = BITRATE_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if ok {
        if applied_kbps > 0 {
            state.applied_kbps = applied_kbps;
        }
        state.requested_kbps = 0;
        state.auto_active = auto_active && state.can_restore_auto;
        let chinese = CONTROL_STATE
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .chinese;
        let toast = if state.auto_active {
            if chinese {
                "已无中断切换为自动码率".to_string()
            } else {
                "Bitrate hot-applied: Automatic".to_string()
            }
        } else if chinese {
            format!("已无中断切换码率至 {:.1} Mbps", f64::from(state.applied_kbps) / 1000.0)
        } else {
            format!("Bitrate hot-applied: {:.1} Mbps", f64::from(state.applied_kbps) / 1000.0)
        };
        push_hot_apply_toast(toast);
    } else {
        state.requested_kbps = -1;
        let chinese = CONTROL_STATE
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .chinese;
        push_hot_apply_toast(if chinese {
            "主机未确认码率变更"
        } else {
            "Host could not confirm bitrate change"
        });
    }
    ok
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_bitrate_state(out: *mut BitrateState) -> bool {
    if out.is_null() {
        return false;
    }
    *out = *BITRATE_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    true
}

#[no_mangle]
pub extern "C" fn pl_client_stream_controls_reset() {
    *CONTROL_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = ControlState {
        chinese: true,
        local_cursor_available: true,
        ..ControlState::default()
    };
    MIC_DETAIL
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clear();
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_controls_get(out: *mut ControlState) -> bool {
    if out.is_null() {
        return false;
    }
    *out = *CONTROL_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    true
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_controls_set(state: *const ControlState) {
    if let Some(state) = state.as_ref() {
        *CONTROL_STATE
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = *state;
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_controls_set_mic(
    mic_state: i32,
    detail_utf8: *const c_char,
) {
    CONTROL_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .mic_state = mic_state.clamp(0, 4);
    let detail = if detail_utf8.is_null() {
        String::new()
    } else {
        CStr::from_ptr(detail_utf8).to_string_lossy().into_owned()
    };
    *MIC_DETAIL.lock().unwrap_or_else(|error| error.into_inner()) = detail;
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_controls_get_mic_detail(
    buf: *mut c_char,
    buf_len: usize,
) -> usize {
    let detail = MIC_DETAIL.lock().unwrap_or_else(|error| error.into_inner());
    let bytes = detail.as_bytes();
    if !buf.is_null() && buf_len > 0 {
        let copy_len = bytes.len().min(buf_len - 1);
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf.cast::<u8>(), copy_len);
        *buf.add(copy_len) = 0;
    }
    bytes.len()
}

#[no_mangle]
pub extern "C" fn pl_client_stream_controls_request_disconnect() {
    CONTROL_STATE
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .disconnect_requested = true;
}
