use std::{
    ffi::{c_char, c_void},
    slice,
    sync::Arc,
};

use crate::{
    platform::{register_platform_bridge, AudioSink, ClientPlatformBridge, VideoSink},
    session::{self, StartParams},
};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PlClientCallbacks {
    pub context: *mut c_void,
    pub stage_starting: Option<extern "C" fn(*mut c_void, i32)>,
    pub stage_complete: Option<extern "C" fn(*mut c_void, i32)>,
    pub stage_failed: Option<extern "C" fn(*mut c_void, i32, i32)>,
    pub connection_started: Option<extern "C" fn(*mut c_void)>,
    pub connection_terminated: Option<extern "C" fn(*mut c_void, i32)>,
    pub connection_status_update: Option<extern "C" fn(*mut c_void, i32)>,
    pub rumble: Option<extern "C" fn(*mut c_void, u16, u16, u16)>,
    pub rumble_triggers: Option<extern "C" fn(*mut c_void, u16, u16, u16)>,
    pub set_motion_event_state: Option<extern "C" fn(*mut c_void, u16, u8, u16)>,
    pub set_controller_led: Option<extern "C" fn(*mut c_void, u16, u8, u8, u8)>,
    pub set_hdr_mode: Option<extern "C" fn(*mut c_void, bool, *const u8, usize)>,
    pub dr_setup: Option<extern "C" fn(*mut c_void, i32, i32, i32, i32) -> i32>,
    pub dr_start: Option<extern "C" fn(*mut c_void)>,
    pub dr_stop: Option<extern "C" fn(*mut c_void)>,
    pub dr_cleanup: Option<extern "C" fn(*mut c_void)>,
    pub dr_submit_decode_unit:
        Option<extern "C" fn(*mut c_void, *const u8, usize, i32, i32, i32, u16, i64, i64) -> i32>,
    pub ar_init: Option<extern "C" fn(*mut c_void, i32, i32, i32) -> i32>,
    pub ar_start: Option<extern "C" fn(*mut c_void)>,
    pub ar_stop: Option<extern "C" fn(*mut c_void)>,
    pub ar_cleanup: Option<extern "C" fn(*mut c_void)>,
    pub ar_play_sample: Option<extern "C" fn(*mut c_void, *const i16, usize)>,
}

unsafe impl Send for PlClientCallbacks {}
unsafe impl Sync for PlClientCallbacks {}

struct CVideoSink(PlClientCallbacks);
impl VideoSink for CVideoSink {
    fn submit_decode_unit(
        &mut self,
        data: &[u8],
        unit_type: i32,
        frame_number: i32,
        frame_type: i32,
        host_latency_100us: u16,
        receive_time_ms: i64,
        enqueue_time_ms: i64,
    ) -> i32 {
        match self.0.dr_submit_decode_unit {
            Some(cb) => cb(
                self.0.context,
                data.as_ptr(),
                data.len(),
                unit_type,
                frame_number,
                frame_type,
                host_latency_100us,
                receive_time_ms,
                enqueue_time_ms,
            ),
            None => 0,
        }
    }
}

struct CAudioSink(PlClientCallbacks);
impl AudioSink for CAudioSink {
    fn play_sample(&mut self, pcm: &[i16]) {
        if let Some(cb) = self.0.ar_play_sample {
            cb(self.0.context, pcm.as_ptr(), pcm.len());
        }
    }
}

struct CPlatformBridge(PlClientCallbacks);

const MAX_CSTR_BYTES: usize = 64 * 1024;
const MAX_UTF8_BYTES: usize = 64 * 1024;

#[inline]
fn ffi_guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(fallback)
}

struct TermState {
    handles: Vec<std::thread::JoinHandle<()>>,
    active_threads: Vec<std::thread::ThreadId>,
    draining: bool,
}

static ACTIVE_C_SESSION: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SESSION_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static TERMINATION_STATE: (std::sync::Mutex<TermState>, std::sync::Condvar) = (
    std::sync::Mutex::new(TermState {
        handles: Vec::new(),
        active_threads: Vec::new(),
        draining: false,
    }),
    std::sync::Condvar::new(),
);

fn drain_termination_threads() {
    let current_id = std::thread::current().id();
    let handles: Vec<_> = {
        let mut st = TERMINATION_STATE
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Never block inside a `pl-c-term` termination callback thread waiting on
        // sibling termination callbacks (which could also call `stop()` -> deadlock).
        if st.active_threads.contains(&current_id) {
            return;
        }
        while st.draining {
            st = TERMINATION_STATE
                .1
                .wait(st)
                .unwrap_or_else(|e| e.into_inner());
            if st.active_threads.contains(&current_id) {
                return;
            }
        }
        st.draining = true;
        std::mem::take(&mut st.handles)
    };
    struct DrainGuard;
    impl Drop for DrainGuard {
        fn drop(&mut self) {
            let mut st = TERMINATION_STATE
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            st.draining = false;
            TERMINATION_STATE.1.notify_all();
        }
    }
    let _drain_guard = DrainGuard;
    for h in handles {
        if h.thread().id() != current_id {
            let _ = h.join();
        }
    }
    let mut st = TERMINATION_STATE
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    while st.active_threads.iter().any(|&id| id != current_id) {
        st = TERMINATION_STATE
            .1
            .wait(st)
            .unwrap_or_else(|e| e.into_inner());
    }
}

impl ClientPlatformBridge for CPlatformBridge {
    fn cl_stage_starting(&self, stage: i32) {
        if let Some(cb) = self.0.stage_starting {
            cb(self.0.context, stage);
        }
    }
    fn cl_stage_complete(&self, stage: i32) {
        if let Some(cb) = self.0.stage_complete {
            cb(self.0.context, stage);
        }
    }
    fn cl_stage_failed(&self, stage: i32, error_code: i32) {
        if let Some(cb) = self.0.stage_failed {
            cb(self.0.context, stage, error_code);
        }
    }
    fn cl_connection_started(&self) {
        if let Some(cb) = self.0.connection_started {
            cb(self.0.context);
        }
    }
    fn cl_connection_terminated_async(&self, error_code: i32) {
        if !ACTIVE_C_SESSION.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let gen = SESSION_GENERATION.load(std::sync::atomic::Ordering::Acquire);
        let ctx_addr = self.0.context as usize;
        let func = self.0.connection_terminated;
        let mut st = TERMINATION_STATE
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let spawned = std::thread::Builder::new()
            .name("pl-c-term".into())
            .spawn(move || {
                struct ActiveGuard(std::thread::ThreadId);
                impl Drop for ActiveGuard {
                    fn drop(&mut self) {
                        let mut guard = TERMINATION_STATE
                            .0
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        guard.active_threads.retain(|&id| id != self.0);
                        TERMINATION_STATE.1.notify_all();
                    }
                }
                let _guard = ActiveGuard(std::thread::current().id());
                if ACTIVE_C_SESSION.load(std::sync::atomic::Ordering::Acquire)
                    && SESSION_GENERATION.load(std::sync::atomic::Ordering::Acquire) == gen
                {
                    if let Some(f) = func {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            f(ctx_addr as *mut c_void, error_code);
                        }));
                    }
                }
            });
        if let Ok(handle) = spawned {
            st.handles.retain(|h| !h.is_finished());
            st.active_threads.push(handle.thread().id());
            st.handles.push(handle);
        }
    }
    fn cl_rumble(&self, controller: u16, low_freq: u16, high_freq: u16) {
        if let Some(cb) = self.0.rumble {
            cb(self.0.context, controller, low_freq, high_freq);
        }
    }
    fn cl_connection_status_update(&self, status: i32) {
        if let Some(cb) = self.0.connection_status_update {
            cb(self.0.context, status);
        }
    }
    fn cl_set_hdr_mode(&self, enabled: bool, metadata_le_bytes: Option<&[u8]>) {
        if let Some(cb) = self.0.set_hdr_mode {
            match metadata_le_bytes {
                Some(b) => cb(self.0.context, enabled, b.as_ptr(), b.len()),
                None => cb(self.0.context, enabled, std::ptr::null(), 0),
            }
        }
    }
    fn cl_rumble_triggers(&self, controller: u16, left: u16, right: u16) {
        if let Some(cb) = self.0.rumble_triggers {
            cb(self.0.context, controller, left, right);
        }
    }
    fn cl_set_motion_event_state(&self, controller: u16, motion_type: u8, report_rate_hz: u16) {
        if let Some(cb) = self.0.set_motion_event_state {
            cb(self.0.context, controller, motion_type, report_rate_hz);
        }
    }
    fn cl_set_controller_led(&self, controller: u16, r: u8, g: u8, b: u8) {
        if let Some(cb) = self.0.set_controller_led {
            cb(self.0.context, controller, r, g, b);
        }
    }
    fn dr_setup(&self, video_format: i32, width: i32, height: i32, redraw_rate: i32) -> i32 {
        self.0.dr_setup.map_or(0, |cb| {
            cb(self.0.context, video_format, width, height, redraw_rate)
        })
    }
    fn dr_start(&self) {
        if let Some(cb) = self.0.dr_start {
            cb(self.0.context);
        }
    }
    fn dr_stop(&self) {
        if let Some(cb) = self.0.dr_stop {
            cb(self.0.context);
        }
    }
    fn dr_cleanup(&self) {
        if let Some(cb) = self.0.dr_cleanup {
            cb(self.0.context);
        }
    }
    fn open_video_sink(&self) -> Option<Box<dyn VideoSink>> {
        Some(Box::new(CVideoSink(self.0)))
    }
    fn ar_init(&self, audio_config: i32, sample_rate: i32, samples_per_frame: i32) -> i32 {
        self.0
            .ar_init
            .map_or(0, |cb| cb(self.0.context, audio_config, sample_rate, samples_per_frame))
    }
    fn ar_start(&self) {
        if let Some(cb) = self.0.ar_start {
            cb(self.0.context);
        }
    }
    fn ar_stop(&self) {
        if let Some(cb) = self.0.ar_stop {
            cb(self.0.context);
        }
    }
    fn ar_cleanup(&self) {
        if let Some(cb) = self.0.ar_cleanup {
            cb(self.0.context);
        }
    }
    fn open_audio_sink(&self, _default_pcm_len: usize) -> Option<Box<dyn AudioSink>> {
        Some(Box::new(CAudioSink(self.0)))
    }
}

#[repr(C)]
pub struct PlClientStartConfig {
    pub address: *const c_char,
    pub app_version: *const c_char,
    pub rtsp_session_url: *const c_char,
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

unsafe fn opt_cstr(ptr: *const c_char) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let mut len = 0usize;
    while len < MAX_CSTR_BYTES {
        if *ptr.add(len) == 0 {
            let bytes = slice::from_raw_parts(ptr as *const u8, len);
            return std::str::from_utf8(bytes).ok().map(str::to_owned);
        }
        len += 1;
    }
    None
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_engine_direct_lan_route(
    address: *const c_char,
    http_port: u16,
    https_port: u16,
) -> bool {
    ffi_guard(false, || {
        opt_cstr(address)
            .is_some_and(|address| crate::rtsp::direct_lan_route(&address, http_port, https_port))
    })
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_engine_verified_lan_route(
    address: *const c_char,
    http_port: u16,
    https_port: u16,
    rtsp_session_url: *const c_char,
) -> bool {
    ffi_guard(false, || {
        let (Some(address), Some(session_url)) = (opt_cstr(address), opt_cstr(rtsp_session_url))
        else {
            return false;
        };
        crate::rtsp::verified_lan_route(&address, http_port, https_port, &session_url)
    })
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_engine_register_callbacks(callbacks: *const PlClientCallbacks) -> bool {
    ffi_guard(false, || {
        if callbacks.is_null() {
            return false;
        }
        register_platform_bridge(Arc::new(CPlatformBridge(*callbacks)))
    })
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_engine_start(cfg: *const PlClientStartConfig) -> i32 {
    pl_client_engine_start_with_bitrate(cfg, -1)
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_engine_start_with_bitrate(
    cfg: *const PlClientStartConfig, tuning: i32,
) -> i32 {
    ffi_guard(-1, || {
        if cfg.is_null() {
            return -1;
        }
        let c = &*cfg;
        let Some(address) = opt_cstr(c.address) else {
            return -1;
        };
        let Some(app_version) = opt_cstr(c.app_version) else {
            return -1;
        };
        session::start_connection_with_bitrate_hook(
            StartParams {
                address,
                app_version,
                rtsp_session_url: opt_cstr(c.rtsp_session_url),
                server_codec_modes: c.server_codec_modes,
                width: c.width,
                height: c.height,
                fps: c.fps,
                bitrate_kbps: c.bitrate_kbps,
                packet_size: c.packet_size,
                streaming_remotely: c.streaming_remotely,
                audio_configuration: c.audio_configuration,
                supported_video_formats: c.supported_video_formats,
                client_refresh_rate_x100: c.client_refresh_rate_x100,
                ri_aes_key: c.ri_aes_key,
                ri_key_id: c.ri_key_id,
                video_capabilities: c.video_capabilities,
                color_space: c.color_space,
                color_range: c.color_range,
            },
            (0..=2).contains(&tuning).then_some(tuning),
            |active| {
                if active {
                    drain_termination_threads();
                    SESSION_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    ACTIVE_C_SESSION.store(true, std::sync::atomic::Ordering::Release);
                } else {
                    ACTIVE_C_SESSION.store(false, std::sync::atomic::Ordering::Release);
                    SESSION_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    drain_termination_threads();
                }
            },
        )
    })
}

#[no_mangle]
pub extern "C" fn pl_client_engine_stop() {
    ffi_guard((), || {
        ACTIVE_C_SESSION.store(false, std::sync::atomic::Ordering::Release);
        SESSION_GENERATION.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        session::stop_connection();
        ACTIVE_C_SESSION.store(false, std::sync::atomic::Ordering::Release);
        drain_termination_threads();
    });
}

#[no_mangle]
pub extern "C" fn pl_client_engine_interrupt() {
    ffi_guard((), session::interrupt_connection);
}

#[no_mangle]
pub extern "C" fn pl_client_engine_request_idr() {
    ffi_guard((), session::request_idr);
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_piulink_control(op: i32, value: i32) -> i32 {
    ffi_guard(-1, || session::send_piulink_control(op, value))
}

#[no_mangle]
pub extern "C" fn pl_client_engine_get_piulink_ack(op: i32) -> i32 {
    ffi_guard(-1, || session::get_piulink_ack(op))
}

#[no_mangle]
pub extern "C" fn pl_client_engine_estimated_rtt() -> i64 {
    ffi_guard(-1, session::estimated_rtt_info)
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_mouse_move(dx: i16, dy: i16) {
    ffi_guard((), || session::send_mouse_move(dx, dy));
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_mouse_position(x: i16, y: i16, ref_w: i16, ref_h: i16) {
    ffi_guard((), || session::send_mouse_position(x, y, ref_w, ref_h));
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_mouse_button(event: u8, button: u8) {
    ffi_guard((), || {
        if !matches!(event, 0x07 | 0x08) || !(1..=5).contains(&button) {
            return;
        }
        if let (Ok(ev), Ok(btn)) = (i8::try_from(event), i8::try_from(button)) {
            session::send_mouse_button(ev, btn);
        }
    });
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_keyboard(code: i16, action: u8, modifiers: u8, flags: u8) {
    ffi_guard((), || {
        if !matches!(action, 0x03 | 0x04) || modifiers > 0x1f || flags > i8::MAX as u8 {
            return;
        }
        if let (Ok(act), Ok(mods), Ok(fl)) = (
            i8::try_from(action),
            i8::try_from(modifiers),
            i8::try_from(flags),
        ) {
            session::send_keyboard_input(code, act, mods, fl);
        }
    });
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_scroll(clicks: i16) {
    ffi_guard((), || session::send_high_res_scroll(clicks));
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_hscroll(clicks: i16) {
    ffi_guard((), || session::send_high_res_hscroll(clicks));
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_engine_send_utf8(text: *const u8, len: usize) {
    ffi_guard((), || {
        if text.is_null() || len == 0 || len > MAX_UTF8_BYTES || len > isize::MAX as usize {
            return;
        }
        session::send_utf8_text(slice::from_raw_parts(text, len));
    });
}

#[no_mangle]
pub extern "C" fn pl_client_engine_host_feature_flags() -> u32 {
    ffi_guard(0, session::host_feature_flags)
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_touch(
    event: u8,
    pointer: u32,
    x: f32,
    y: f32,
    pressure: f32,
    major: f32,
    minor: f32,
    rotation: u16,
) -> i32 {
    ffi_guard(-1, || {
        session::send_touch_event(event, pointer, x, y, pressure, major, minor, rotation)
    })
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_pen(
    event: u8,
    tool: u8,
    buttons: u8,
    x: f32,
    y: f32,
    pressure: f32,
    major: f32,
    minor: f32,
    rotation: u16,
    tilt: u8,
) -> i32 {
    ffi_guard(-1, || {
        session::send_pen_event(event, tool, buttons, x, y, pressure, major, minor, rotation, tilt)
    })
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_controller_arrival(
    slot: u8,
    active_mask: u16,
    controller_type: u8,
    buttons: u32,
    capabilities: u16,
) -> i32 {
    ffi_guard(-1, || {
        session::send_controller_arrival(slot, active_mask, controller_type, buttons, capabilities)
    })
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_controller_battery(
    slot: u8,
    battery_state: u8,
    battery_percentage: u8,
) -> i32 {
    ffi_guard(-1, || {
        session::send_controller_battery(slot, battery_state, battery_percentage)
    })
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_controller_motion(
    slot: u8,
    motion_type: u8,
    x: f32,
    y: f32,
    z: f32,
) -> i32 {
    ffi_guard(-1, || {
        session::send_controller_motion(slot, motion_type, x, y, z)
    })
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_controller_touch(
    slot: u8,
    event: u8,
    pointer: u32,
    x: f32,
    y: f32,
    pressure: f32,
) -> i32 {
    ffi_guard(-1, || {
        session::send_controller_touch(slot, event, pointer, x, y, pressure)
    })
}

#[no_mangle]
pub extern "C" fn pl_client_engine_send_multi_controller(
    slot: i16,
    active_mask: i16,
    buttons: i32,
    lt: u8,
    rt: u8,
    lx: i16,
    ly: i16,
    rx: i16,
    ry: i16,
) {
    ffi_guard((), || {
        session::send_multi_controller(slot, active_mask, buttons, lt, rt, lx, ly, rx, ry);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::CString,
        io::Read,
        net::TcpListener,
        sync::{mpsc, Mutex},
        thread,
        time::Duration,
    };

    #[test]
    fn apple_route_checks_require_the_same_private_host_and_port_family() {
        let host = c"192.168.1.8".as_ptr();
        unsafe {
            assert!(pl_client_engine_direct_lan_route(host, 47989, 47984));
            assert!(pl_client_engine_direct_lan_route(host, 48989, 48984));
            assert!(!pl_client_engine_direct_lan_route(host, 48989, 47984));
            assert!(pl_client_engine_verified_lan_route(
                host, 48989, 48984, c"rtspenc://192.168.1.8:49010/".as_ptr()
            ));
            assert!(!pl_client_engine_verified_lan_route(
                host, 48989, 48984, c"rtspenc://192.168.1.8:48010/".as_ptr()
            ));
            assert!(pl_client_engine_direct_lan_route(host, 45691, 45686));
            assert!(pl_client_engine_verified_lan_route(
                host, 45691, 45686, c"rtspenc://192.168.1.8:45712/".as_ptr()
            ));
            for url in [
                c"rtsp://192.168.1.8:45712",
                c"rtspenc://192.168.1.9:45712",
                c"rtspenc://192.168.1.8:48010",
                c"rtspenc://192.168.1.8:45712?other=1",
                c"rtspenc://192.168.1.8:45712/#fragment",
                c"rtspenc://guest@192.168.1.8:45712",
                c"rtspenc://192.168.1.8:+45712",
                c"rtspenc://192.168.1.8",
            ] {
                assert!(!pl_client_engine_verified_lan_route(host, 45691, 45686, url.as_ptr()));
            }
            assert!(!pl_client_engine_verified_lan_route(
                host, 45691, 47984, c"rtspenc://192.168.1.8:45712".as_ptr()
            ));
            assert!(!pl_client_engine_verified_lan_route(host, 45691, 45686, std::ptr::null()));
            for address in [c"127.0.0.1", c"192.168.01.8", c"203.0.113.1", c"host.local", c"fd00::8"] {
                assert!(!pl_client_engine_direct_lan_route(address.as_ptr(), 47989, 47984));
            }
            assert!(pl_client_engine_direct_lan_route(c"10.1.2.3".as_ptr(), 65514, 65509));
            assert!(!pl_client_engine_direct_lan_route(host, 65515, 65510));
            assert!(!pl_client_engine_direct_lan_route(std::ptr::null(), 47989, 47984));
        }
    }

    static STAGES: Mutex<Vec<(usize, i32)>> = Mutex::new(Vec::new());

    extern "C" fn record_stage(context: *mut c_void, stage: i32) {
        STAGES.lock().unwrap().push((context as usize, stage));
    }

    fn callbacks(context: usize) -> PlClientCallbacks {
        // C callback pointers are nullable, and a null context is permitted.
        let mut callbacks: PlClientCallbacks = unsafe { std::mem::zeroed() };
        callbacks.context = context as *mut c_void;
        callbacks.stage_starting = Some(record_stage);
        callbacks
    }

    fn start(url: &str, version: &str) -> i32 {
        let address = CString::new("127.0.0.1").unwrap();
        let version = CString::new(version).unwrap();
        let url = CString::new(url).unwrap();
        let config = PlClientStartConfig {
            address: address.as_ptr(),
            app_version: version.as_ptr(),
            rtsp_session_url: url.as_ptr(),
            server_codec_modes: 1,
            width: 640,
            height: 360,
            fps: 30,
            bitrate_kbps: 4000,
            packet_size: 1024,
            streaming_remotely: 0,
            audio_configuration: 0x0003_02ca,
            supported_video_formats: 1,
            client_refresh_rate_x100: 6000,
            ri_aes_key: [0; 16],
            ri_key_id: 0,
            video_capabilities: 0,
            color_space: 1,
            color_range: 0,
        };
        unsafe { pl_client_engine_start(&config) }
    }

    #[test]
    fn interrupt_cancels_a_stalled_handshake_and_next_start_uses_new_callbacks() {
        let _test_guard = crate::session::ENGINE_GLOBAL_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("rtsp://{}", server.local_addr().unwrap());
        let (requests, request_received) = mpsc::channel();
        let (shutdown, release_server) = mpsc::channel();
        let server_thread = thread::spawn(move || {
            let (mut connection, _) = server.accept().unwrap();
            connection
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut first = [0];
            connection.read_exact(&mut first).unwrap();
            assert_eq!(first, [b'O']);
            requests.send(()).unwrap();
            release_server.recv_timeout(Duration::from_secs(5)).unwrap();
        });

        assert!(unsafe { pl_client_engine_register_callbacks(&callbacks(1)) });
        let (finished, completion) = mpsc::channel();
        let streaming = thread::spawn(move || {
            finished.send(start(&url, "7.1.431.-1")).unwrap();
        });
        request_received.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(!unsafe { pl_client_engine_register_callbacks(&callbacks(2)) });

        pl_client_engine_interrupt();
        assert_eq!(completion.recv_timeout(Duration::from_secs(2)).unwrap(), -4);
        streaming.join().unwrap();
        shutdown.send(()).unwrap();
        server_thread.join().unwrap();
        assert!(STAGES
            .lock()
            .unwrap()
            .iter()
            .all(|&(context, _)| context == 1));

        assert!(unsafe { pl_client_engine_register_callbacks(&callbacks(2)) });
        assert_eq!(start("rtsp://127.0.0.1", "malformed"), -1);
        assert_eq!(
            STAGES.lock().unwrap().last().copied(),
            Some((2, crate::net_utils::STAGE_PLATFORM_INIT))
        );
        pl_client_engine_stop();
    }

    #[test]
    fn ffi_guard_contains_panics_and_send_utf8_rejects_oversized_lengths() {
        let guarded = ffi_guard(-7, || panic!("simulated panic across FFI"));
        assert_eq!(guarded, -7);

        let sample = b"hello";
        unsafe {
            // Exceeding MAX_UTF8_BYTES / isize::MAX must return safely without reading out of bounds.
            pl_client_engine_send_utf8(sample.as_ptr(), MAX_UTF8_BYTES + 1);
            pl_client_engine_send_utf8(sample.as_ptr(), usize::MAX);
            pl_client_engine_send_utf8(std::ptr::null(), 5);
        }
        // Invalid mouse/keyboard enums (>= 128 or unknown) must not panic or wrap negative.
        pl_client_engine_send_mouse_button(0xff, 0xff);
        pl_client_engine_send_keyboard(65, 0xff, 0xff, 0xff);
    }

    #[test]
    fn concurrent_termination_callbacks_reentering_stop_do_not_deadlock() {
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let (done_tx, done_rx) = mpsc::channel();
        for _ in 0..2 {
            let b = Arc::clone(&barrier);
            let tx = done_tx.clone();
            let handle = thread::Builder::new()
                .name("pl-c-term-test".into())
                .spawn(move || {
                    struct Guard(std::thread::ThreadId);
                    impl Drop for Guard {
                        fn drop(&mut self) {
                            let mut st = TERMINATION_STATE
                                .0
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            st.active_threads.retain(|&id| id != self.0);
                            TERMINATION_STATE.1.notify_all();
                        }
                    }
                    let _guard = Guard(std::thread::current().id());
                    b.wait();
                    drain_termination_threads();
                    let _ = tx.send(());
                })
                .unwrap();
            let mut st = TERMINATION_STATE
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            st.active_threads.push(handle.thread().id());
            st.handles.push(handle);
        }
        done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        drain_termination_threads();
    }
}
