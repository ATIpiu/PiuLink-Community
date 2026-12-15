use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};

use crate::platform;

mod connect;
mod control;
mod input;
mod media;
mod state;
#[cfg(test)]
mod tests;

pub use input::{
    estimated_rtt_info, get_piulink_ack, host_feature_flags, request_idr, send_controller_arrival,
    send_controller_battery, send_controller_motion, send_controller_touch, send_high_res_hscroll,
    send_high_res_scroll, send_keyboard_input, send_mouse_button, send_mouse_move,
    send_mouse_move_as_position, send_mouse_position, send_multi_controller, send_pen_event,
    send_piulink_control, send_touch_event, send_utf8_text, video_frame_progress,
};

use state::{ActiveSession, CommandSender, SharedTelemetry};

pub const LI_ERR_UNSUPPORTED: i32 = -5501;

static NETWORK_HANDLE: AtomicU64 = AtomicU64::new(0);
static SESSION_LIFECYCLE: Mutex<()> = Mutex::new(());
static SESSION_STOP: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
static ACTIVE_SESSION: Mutex<Option<ActiveSession>> = Mutex::new(None);

pub enum SessionCommand {
    Utf8Text(String),
    Input {
        bytes: Vec<u8>,
        channel: u8,
        reliable: bool,
    },
    PiuLink {
        op: i32,
        value: i32,
    },
    RequestIdr,
}

pub fn set_network_handle(handle: u64) {
    NETWORK_HANDLE.store(handle, Ordering::Release);
}

pub fn network_handle() -> u64 {
    NETWORK_HANDLE.load(Ordering::Acquire)
}

pub fn interrupt_connection() {
    if let Ok(current) = SESSION_STOP.lock() {
        if let Some(stopped) = current.as_ref() {
            stopped.store(true, Ordering::Release);
        }
    }
}

pub fn stop_connection() {
    interrupt_connection();
    let Ok(_lifecycle) = SESSION_LIFECYCLE.lock() else {
        return;
    };
    interrupt_connection();
    stop_active_session();
    if let Ok(mut current) = SESSION_STOP.lock() {
        *current = None;
    }
}

pub(crate) fn with_idle_lifecycle(register: impl FnOnce() -> bool) -> bool {
    let Ok(_lifecycle) = SESSION_LIFECYCLE.try_lock() else {
        return false;
    };
    if ACTIVE_SESSION.lock().map_or(true, |active| active.is_some()) {
        return false;
    }
    register()
}

fn stop_active_session() {
    let session = ACTIVE_SESSION.lock().ok().and_then(|mut g| g.take());
    if let Some(mut s) = session {
        s.stopped.store(true, Ordering::Release);
        platform::dr_stop();
        platform::ar_stop();
        if let Some(h) = s.video_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = s.audio_thread.take() {
            let _ = h.join();
        }
        if let Some(h) = s.control_thread.take() {
            let _ = h.join();
        }
        platform::dr_cleanup();
        platform::ar_cleanup();
    }
}

pub struct StartParams {
    pub address: String,
    pub app_version: String,
    pub rtsp_session_url: Option<String>,
    pub server_codec_modes: u32,
    pub width: i32,
    pub height: i32,
    pub fps: i32,
    pub bitrate_kbps: i32,
    pub packet_size: i32,
    pub streaming_remotely: i32,
    pub audio_configuration: i32,
    pub supported_video_formats: u32,
    pub client_refresh_rate_x100: i32,
    pub ri_aes_key: [u8; 16],
    pub ri_key_id: u32,
    pub video_capabilities: i32,
    pub color_space: i32,
    pub color_range: i32,
}

impl Drop for StartParams {
    fn drop(&mut self) {
        for byte in &mut self.ri_aes_key {
            unsafe { std::ptr::write_volatile(byte, 0) };
        }
    }
}

pub fn start_connection(params: StartParams) -> i32 {
    start_connection_with_bitrate_hook(params, None, |_| {})
}

pub(crate) fn start_connection_with_bitrate_hook(
    params: StartParams,
    tuning: Option<i32>,
    on_active: impl Fn(bool),
) -> i32 {
    let Ok(_lifecycle) = SESSION_LIFECYCLE.try_lock() else {
        return -2;
    };
    let stopped = Arc::new(AtomicBool::new(false));
    {
        let Ok(mut current) = SESSION_STOP.lock() else {
            return -2;
        };
        if let Some(previous) = current.replace(Arc::clone(&stopped)) {
            previous.store(true, Ordering::Release);
        }
    }
    stop_active_session();
    on_active(true);
    let result = connect::start_session(params, tuning, &stopped);
    if result != 0 {
        on_active(false);
        if let Ok(mut current) = SESSION_STOP.lock() {
            *current = None;
        }
    }
    result
}

fn set_active_session(session: ActiveSession) {
    if let Ok(mut guard) = ACTIVE_SESSION.lock() {
        *guard = Some(session);
    }
}

fn with_session<F, R>(default: R, f: F) -> R
where
    F: FnOnce(&CommandSender, &SharedTelemetry) -> R,
{
    let Ok(guard) = ACTIVE_SESSION.lock() else {
        return default;
    };
    let Some(ref s) = *guard else {
        return default;
    };
    f(&s.cmd_tx, &s.telemetry)
}
