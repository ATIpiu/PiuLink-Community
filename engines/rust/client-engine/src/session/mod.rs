use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::ThreadId,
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

use state::{ActiveSession, CommandSender, SharedTelemetry, StartState};

pub const LI_ERR_UNSUPPORTED: i32 = -5501;

struct LifecycleState {
    generation: u64,
    connecting: Option<(u64, Arc<AtomicBool>)>,
    active: Option<(u64, ActiveSession)>,
    teardown_threads: Vec<ThreadId>,
}

#[cfg(test)]
pub(crate) static ENGINE_GLOBAL_TEST_LOCK: Mutex<()> = Mutex::new(());

static NETWORK_HANDLE: AtomicU64 = AtomicU64::new(0);
static LIFECYCLE: (Mutex<LifecycleState>, Condvar) = (
    Mutex::new(LifecycleState {
        generation: 0,
        connecting: None,
        active: None,
        teardown_threads: Vec::new(),
    }),
    Condvar::new(),
);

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
    if let Ok(st) = LIFECYCLE.0.lock() {
        if let Some((_, ref stopped)) = st.connecting {
            stopped.store(true, Ordering::Release);
        }
        if let Some((_, ref session)) = st.active {
            session.stopped.store(true, Ordering::Release);
        }
    }
}

pub fn stop_connection() {
    let current_tid = std::thread::current().id();
    let active_to_stop = {
        let mut st = LIFECYCLE.0.lock().unwrap_or_else(|e| e.into_inner());
        st.generation = st.generation.wrapping_add(1);
        if let Some((_, connecting_stop)) = st.connecting.take() {
            connecting_stop.store(true, Ordering::Release);
        }
        let taken = st.active.take().map(|(_, s)| s);
        if taken.is_some() {
            st.teardown_threads.push(current_tid);
        }
        LIFECYCLE.1.notify_all();
        taken
    };
    if let Some(session) = active_to_stop {
        struct TeardownGuard(ThreadId);
        impl Drop for TeardownGuard {
            fn drop(&mut self) {
                let mut st = LIFECYCLE.0.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(pos) = st.teardown_threads.iter().position(|&id| id == self.0) {
                    st.teardown_threads.swap_remove(pos);
                }
                LIFECYCLE.1.notify_all();
            }
        }
        let _guard = TeardownGuard(current_tid);
        teardown_active_session(session);
    }
}

pub(crate) fn with_idle_lifecycle(register: impl FnOnce() -> bool) -> bool {
    let current_tid = std::thread::current().id();
    let mut st = LIFECYCLE.0.lock().unwrap_or_else(|e| e.into_inner());
    while st.teardown_threads.iter().any(|&id| id != current_tid) {
        st = LIFECYCLE.1.wait(st).unwrap_or_else(|e| e.into_inner());
    }
    if st.active.is_some() {
        return false;
    }
    if let Some((_, ref stopped)) = st.connecting {
        if !stopped.load(Ordering::Acquire) {
            return false;
        }
    }
    register()
}

pub(super) fn is_generation_current(gen: u64) -> bool {
    LIFECYCLE
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .generation
        == gen
}

pub(super) fn teardown_active_session(mut s: ActiveSession) {
    s.stopped.store(true, Ordering::Release);
    if let Ok(mut gate) = s.start_gate.0.lock() {
        if *gate == StartState::Pending {
            *gate = StartState::Aborted;
            s.start_gate.1.notify_all();
        }
    }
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

/// Start a native session with the same optional bitrate policy as the C bridge.
/// None keeps a fixed target. 0, 1 and 2 select balanced, quality and stability.
pub fn start_connection_with_bitrate(params: StartParams, tuning: Option<i32>) -> i32 {
    start_connection_with_bitrate_hook(params, tuning.filter(|v| (0..=2).contains(v)), |_| {})
}

pub(crate) fn start_connection_with_bitrate_hook(
    params: StartParams,
    tuning: Option<i32>,
    on_active: impl Fn(bool),
) -> i32 {
    let current_tid = std::thread::current().id();
    let stopped = Arc::new(AtomicBool::new(false));
    let (my_gen, previous_active) = {
        let mut st = LIFECYCLE.0.lock().unwrap_or_else(|e| e.into_inner());
        while st.teardown_threads.iter().any(|&id| id != current_tid) {
            st = LIFECYCLE.1.wait(st).unwrap_or_else(|e| e.into_inner());
        }
        st.generation = st.generation.wrapping_add(1);
        let gen = st.generation;
        if let Some((_, prev_stop)) = st.connecting.replace((gen, Arc::clone(&stopped))) {
            prev_stop.store(true, Ordering::Release);
        }
        let prev_active = st.active.take().map(|(_, s)| s);
        if prev_active.is_some() {
            st.teardown_threads.push(current_tid);
        }
        (gen, prev_active)
    };

    if let Some(prev) = previous_active {
        struct PrevTeardownGuard(ThreadId);
        impl Drop for PrevTeardownGuard {
            fn drop(&mut self) {
                let mut st = LIFECYCLE.0.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(pos) = st.teardown_threads.iter().position(|&id| id == self.0) {
                    st.teardown_threads.swap_remove(pos);
                }
                LIFECYCLE.1.notify_all();
            }
        }
        let _guard = PrevTeardownGuard(current_tid);
        teardown_active_session(prev);
    }

    on_active(true);
    let result = connect::start_session(params, tuning, &stopped, my_gen);
    if result != 0 {
        let still_current = {
            let mut st = LIFECYCLE.0.lock().unwrap_or_else(|e| e.into_inner());
            if st.connecting.as_ref().is_some_and(|(g, _)| *g == my_gen) {
                st.connecting = None;
            }
            LIFECYCLE.1.notify_all();
            st.generation == my_gen
        };
        if still_current {
            on_active(false);
        }
    }
    result
}

pub(super) fn try_commit_active_session(
    gen: u64,
    session: ActiveSession,
) -> Result<(), ActiveSession> {
    let mut st = LIFECYCLE.0.lock().unwrap_or_else(|e| e.into_inner());
    if st.generation != gen || session.stopped.load(Ordering::Acquire) {
        if st.connecting.as_ref().is_some_and(|(g, _)| *g == gen) {
            st.connecting = None;
            LIFECYCLE.1.notify_all();
        }
        return Err(session);
    }
    if st.connecting.as_ref().is_some_and(|(g, _)| *g == gen) {
        st.connecting = None;
    }
    st.active = Some((gen, session));
    LIFECYCLE.1.notify_all();
    Ok(())
}

pub(super) fn stop_session_if_generation(gen: u64) {
    let current_tid = std::thread::current().id();
    let taken = {
        let mut st = LIFECYCLE.0.lock().unwrap_or_else(|e| e.into_inner());
        if st.active.as_ref().is_some_and(|(g, _)| *g == gen) {
            let s = st.active.take().map(|(_, s)| s);
            if s.is_some() {
                st.teardown_threads.push(current_tid);
            }
            LIFECYCLE.1.notify_all();
            s
        } else {
            None
        }
    };
    if let Some(s) = taken {
        struct GenTeardownGuard(ThreadId);
        impl Drop for GenTeardownGuard {
            fn drop(&mut self) {
                let mut st = LIFECYCLE.0.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(pos) = st.teardown_threads.iter().position(|&id| id == self.0) {
                    st.teardown_threads.swap_remove(pos);
                }
                LIFECYCLE.1.notify_all();
            }
        }
        let _guard = GenTeardownGuard(current_tid);
        teardown_active_session(s);
    }
}

fn with_session<F, R>(default: R, f: F) -> R
where
    F: FnOnce(&CommandSender, &SharedTelemetry) -> R,
{
    let Ok(guard) = LIFECYCLE.0.lock() else {
        return default;
    };
    let Some((_, ref s)) = guard.active else {
        return default;
    };
    f(&s.cmd_tx, &s.telemetry)
}
