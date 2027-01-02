//! Safe Rust FFI wrappers around `native/macos_player_bridge.m`
//! (VideoToolbox + CoreAudio AudioUnit + Cocoa/IOSurface + GameController + IOKit).

use piulink_client_engine::playout_ring::AudioPlayoutRing;
use serde::Serialize;
#[cfg(target_os = "macos")]
use std::ffi::CString;
use std::sync::Arc;

pub const CODEC_H264: i32 = 1;
pub const CODEC_HEVC: i32 = 2;
pub const CODEC_AV1: i32 = 3;

pub const EV_CLOSE: i32 = 1;
pub const EV_KEY: i32 = 2;
pub const EV_MOUSE_BUTTON: i32 = 3;
pub const EV_MOUSE_ABS: i32 = 4;
pub const EV_MOUSE_REL: i32 = 5;
pub const EV_SCROLL: i32 = 6;
pub const EV_RESIZED: i32 = 7;
pub const EV_TOOLBAR: i32 = 8;
pub const EV_FOCUS_LOST: i32 = 9;
pub const EV_SELECT_DISPLAY: i32 = 10;
pub const EV_SET_ZOOM: i32 = 11;

pub const TOOLBAR_FULLSCREEN: i32 = 1;
pub const TOOLBAR_MOUSE_CAPTURE: i32 = 2;
pub const TOOLBAR_HUD: i32 = 3;
pub const TOOLBAR_IDR: i32 = 4;
pub const TOOLBAR_DISCONNECT: i32 = 5;
pub const TOOLBAR_VIEW_ONLY: i32 = 6;
pub const TOOLBAR_SHORTCUT_CAD: i32 = 7;
pub const TOOLBAR_SHORTCUT_WIN_D: i32 = 8;
pub const TOOLBAR_SHORTCUT_ALT_TAB: i32 = 9;
pub const TOOLBAR_SHORTCUT_TASKMGR: i32 = 10;
pub const TOOLBAR_MIC: i32 = 11;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RawDisplayTab {
    pub index: i32,
    pub title_utf8: *const std::ffi::c_char,
    pub is_primary: bool,
    pub is_current: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RawWindowEvent {
    pub kind: i32,
    pub a: i32,
    pub b: i32,
    pub c: i32,
    pub d: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RawGamepadState {
    pub slot: i16,
    pub active_mask: i16,
    pub button_flags: i32,
    pub lt: u8,
    pub rt: u8,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodecProbeReport {
    pub backend: &'static str,
    pub h264_hw: bool,
    pub hevc_hw: bool,
    pub av1_hw: bool,
    pub core_audio: bool,
    pub cocoa_iosurface: bool,
    pub game_controller: bool,
}

#[cfg(target_os = "macos")]
mod ffi {
    use super::{RawDisplayTab, RawGamepadState, RawWindowEvent};
    use std::ffi::c_void;
    use std::os::raw::c_char;

    extern "C" {
        pub fn pl_vt_probe(out_h264: *mut bool, out_hevc: *mut bool, out_av1: *mut bool);
        pub fn pl_vt_create(
            codec: i32,
            video_format: i32,
            width: i32,
            height: i32,
            window: *mut c_void,
        ) -> *mut c_void;
        pub fn pl_vt_push_param_set(
            dec: *mut c_void,
            kind: i32,
            data: *const u8,
            len: usize,
        );
        pub fn pl_vt_decode_picture(
            dec: *mut c_void,
            data: *const u8,
            len: usize,
            out_decoded_total: *mut u64,
        ) -> i32;
        pub fn pl_vt_decoded_frames(dec: *mut c_void) -> u64;
        pub fn pl_vt_flush(dec: *mut c_void);
        pub fn pl_vt_destroy(dec: *mut c_void);

        pub fn pl_audio_create(sample_rate: u32, channels: u32) -> *mut c_void;
        pub fn pl_audio_create_pull(
            sample_rate: u32,
            channels: u32,
            cb: Option<unsafe extern "C" fn(*mut c_void, *mut i16, u32)>,
            ctx: *mut c_void,
        ) -> *mut c_void;
        pub fn pl_audio_get_sample_rate(audio: *mut c_void) -> u32;
        pub fn pl_audio_take_reopen_requested(audio: *mut c_void) -> bool;
        pub fn pl_audio_play_pcm(
            audio: *mut c_void,
            pcm: *const i16,
            sample_count: u32,
        ) -> i32;
        pub fn pl_audio_destroy(audio: *mut c_void);

        pub fn pl_window_create(
            title_utf8: *const c_char,
            width: i32,
            height: i32,
            fullscreen: bool,
            desktop_mouse: bool,
            keep_awake: bool,
        ) -> *mut c_void;
        pub fn pl_window_poll_events(
            win: *mut c_void,
            out_buf: *mut RawWindowEvent,
            max_count: i32,
        ) -> i32;
        pub fn pl_window_poll_text(
            win: *mut c_void,
            out_buf: *mut u8,
            cap: i32,
        ) -> i32;
        pub fn pl_window_set_hud(win: *mut c_void, text_utf8: *const c_char);
        pub fn pl_window_set_cursor_shape(win: *mut c_void, shape: i32);
        pub fn pl_window_is_mouse_captured(win: *mut c_void) -> bool;
        pub fn pl_window_is_desktop_mouse_mode(win: *mut c_void) -> bool;
        pub fn pl_window_is_focused(win: *mut c_void) -> bool;
        pub fn pl_window_toggle_fullscreen(win: *mut c_void);
        pub fn pl_window_set_fullscreen(win: *mut c_void, value: bool);
        pub fn pl_window_set_compact(win: *mut c_void, value: bool);
        pub fn pl_window_set_cursor_style(win: *mut c_void, visible: bool, scale: i32);
        pub fn pl_window_toggle_mouse_capture(win: *mut c_void);
        pub fn pl_window_set_view_only(win: *mut c_void, view_only: bool);
        pub fn pl_window_set_capture_system_keys(win: *mut c_void, mode: i32);
        pub fn pl_window_set_mic_state(win: *mut c_void, state: i32, available: bool);
        pub fn pl_window_set_zoom_percent(win: *mut c_void, percent: i32);
        pub fn pl_window_show_toast(win: *mut c_void, text_utf8: *const c_char, duration_secs: f64);
        pub fn pl_window_set_status(win: *mut c_void, text_utf8: *const c_char);
        pub fn pl_window_set_displays(
            win: *mut c_void,
            tabs: *const RawDisplayTab,
            count: i32,
            pending_index: i32,
        );
        pub fn pl_window_destroy(win: *mut c_void);

        pub fn pl_gamepads_poll(
            out_buf: *mut RawGamepadState,
            max_count: i32,
            swap_face_buttons: bool,
        ) -> i32;
        pub fn pl_gamepad_rumble(slot: u16, low_freq: u16, high_freq: u16);
        pub fn pl_gamepad_rumble_triggers(slot: u16, left: u16, right: u16);
    }
}

pub fn probe_native_capabilities() -> CodecProbeReport {
    #[cfg(target_os = "macos")]
    {
        let (mut h264, mut hevc, mut av1) = (false, false, false);
        unsafe {
            ffi::pl_vt_probe(&mut h264, &mut hevc, &mut av1);
        }
        CodecProbeReport {
            backend: "VideoToolbox + CoreAudio + Cocoa/IOSurface",
            h264_hw: h264,
            hevc_hw: hevc,
            av1_hw: av1,
            core_audio: true,
            cocoa_iosurface: true,
            game_controller: true,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        CodecProbeReport {
            backend: "stub (non-macOS)",
            h264_hw: false,
            hevc_hw: false,
            av1_hw: false,
            core_audio: false,
            cocoa_iosurface: false,
            game_controller: false,
        }
    }
}

/// Opaque handle to a native Cocoa player window.
pub struct NativeWindow {
    raw: usize,
}

unsafe impl Send for NativeWindow {}
unsafe impl Sync for NativeWindow {}

impl NativeWindow {
    pub fn open(
        title: &str,
        width: u32,
        height: u32,
        fullscreen: bool,
        desktop_mouse: bool,
        keep_awake: bool,
    ) -> Result<Self, String> {
        #[cfg(target_os = "macos")]
        {
            let c_title = CString::new(title).unwrap_or_else(|_| CString::new("PiuLink").unwrap());
            let ptr = unsafe {
                ffi::pl_window_create(
                    c_title.as_ptr(),
                    width as i32,
                    height as i32,
                    fullscreen,
                    desktop_mouse,
                    keep_awake,
                )
            };
            if ptr.is_null() {
                return Err("failed to create macOS Cocoa player window".into());
            }
            Ok(Self { raw: ptr as usize })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (title, width, height, fullscreen, desktop_mouse, keep_awake);
            Err("Cocoa window is only supported on macOS".into())
        }
    }

    pub fn raw_handle(&self) -> usize {
        self.raw
    }

    pub fn poll_events(&self) -> Vec<RawWindowEvent> {
        #[cfg(target_os = "macos")]
        {
            let mut buf = [RawWindowEvent::default(); 64];
            let n = unsafe {
                ffi::pl_window_poll_events(self.raw as *mut std::ffi::c_void, buf.as_mut_ptr(), 64)
            };
            buf[..(n.max(0) as usize)].to_vec()
        }
        #[cfg(not(target_os = "macos"))]
        {
            Vec::new()
        }
    }

    pub fn poll_text(&self) -> Vec<String> {
        #[cfg(target_os = "macos")]
        {
            let mut out = Vec::new();
            let mut buf = [0u8; 1024];
            for _ in 0..64 {
                let n = unsafe {
                    ffi::pl_window_poll_text(
                        self.raw as *mut std::ffi::c_void,
                        buf.as_mut_ptr(),
                        buf.len() as i32,
                    )
                };
                if n <= 0 {
                    break;
                }
                let len = (n as usize).min(buf.len());
                if let Ok(s) = std::str::from_utf8(&buf[..len]) {
                    if !s.is_empty() {
                        out.push(s.to_owned());
                    }
                }
            }
            out
        }
        #[cfg(not(target_os = "macos"))]
        {
            Vec::new()
        }
    }

    pub fn set_hud(&self, text: Option<&str>) {
        #[cfg(target_os = "macos")]
        {
            let ptr = self.raw as *mut std::ffi::c_void;
            match text {
                Some(t) => {
                    if let Ok(c) = CString::new(t) {
                        unsafe { ffi::pl_window_set_hud(ptr, c.as_ptr()) };
                    }
                }
                None => unsafe { ffi::pl_window_set_hud(ptr, std::ptr::null()) },
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = text;
        }
    }

    pub fn set_fullscreen(&self, value: bool) {
        #[cfg(target_os = "macos")]
        unsafe { ffi::pl_window_set_fullscreen(self.raw as *mut std::ffi::c_void, value); }
        #[cfg(not(target_os = "macos"))]
        let _ = value;
    }

    pub fn set_compact(&self, value: bool) {
        #[cfg(target_os = "macos")]
        unsafe { ffi::pl_window_set_compact(self.raw as *mut std::ffi::c_void, value); }
        #[cfg(not(target_os = "macos"))]
        let _ = value;
    }

    pub fn set_cursor_style(&self, visible: bool, scale: i32) {
        #[cfg(target_os = "macos")]
        unsafe { ffi::pl_window_set_cursor_style(self.raw as *mut std::ffi::c_void, visible, scale); }
        #[cfg(not(target_os = "macos"))]
        let _ = (visible, scale);
    }

    pub fn toggle_fullscreen(&self) {
        #[cfg(target_os = "macos")]
        unsafe {
            ffi::pl_window_toggle_fullscreen(self.raw as *mut std::ffi::c_void);
        }
    }

    pub fn toggle_mouse_capture(&self) {
        #[cfg(target_os = "macos")]
        unsafe {
            ffi::pl_window_toggle_mouse_capture(self.raw as *mut std::ffi::c_void);
        }
    }

    pub fn is_mouse_captured(&self) -> bool {
        #[cfg(target_os = "macos")]
        unsafe {
            ffi::pl_window_is_mouse_captured(self.raw as *mut std::ffi::c_void)
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    pub fn is_desktop_mouse_mode(&self) -> bool {
        #[cfg(target_os = "macos")]
        unsafe {
            ffi::pl_window_is_desktop_mouse_mode(self.raw as *mut std::ffi::c_void)
        }
        #[cfg(not(target_os = "macos"))]
        {
            true
        }
    }

    pub fn is_focused(&self) -> bool {
        #[cfg(target_os = "macos")]
        unsafe {
            ffi::pl_window_is_focused(self.raw as *mut std::ffi::c_void)
        }
        #[cfg(not(target_os = "macos"))]
        {
            true
        }
    }

    pub fn set_cursor_shape(&self, shape: i32) {
        #[cfg(target_os = "macos")]
        unsafe {
            ffi::pl_window_set_cursor_shape(self.raw as *mut std::ffi::c_void, shape);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = shape;
        }
    }

    pub fn set_view_only(&self, view_only: bool) {
        #[cfg(target_os = "macos")]
        unsafe {
            ffi::pl_window_set_view_only(self.raw as *mut std::ffi::c_void, view_only);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = view_only;
        }
    }

    pub fn set_capture_system_keys(&self, setting: &str) {
        let mode = match setting.trim().to_ascii_lowercase().as_str() {
            "always" => 2,
            "fullscreen" => 1,
            _ => 0,
        };
        #[cfg(target_os = "macos")]
        unsafe {
            ffi::pl_window_set_capture_system_keys(self.raw as *mut std::ffi::c_void, mode);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = mode;
        }
    }

    pub fn set_mic_state(&self, state: i32, available: bool) {
        #[cfg(target_os = "macos")]
        unsafe {
            ffi::pl_window_set_mic_state(self.raw as *mut std::ffi::c_void, state, available);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (state, available);
        }
    }

    pub fn set_zoom_percent(&self, percent: u16) {
        #[cfg(target_os = "macos")]
        unsafe {
            ffi::pl_window_set_zoom_percent(self.raw as *mut std::ffi::c_void, i32::from(percent));
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = percent;
        }
    }

    pub fn show_toast(&self, text: &str, duration_secs: f64) {
        #[cfg(target_os = "macos")]
        {
            if let Ok(c) = CString::new(text) {
                unsafe {
                    ffi::pl_window_show_toast(
                        self.raw as *mut std::ffi::c_void,
                        c.as_ptr(),
                        duration_secs,
                    );
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (text, duration_secs);
        }
    }

    pub fn set_toolbar_status(&self, text: &str) {
        #[cfg(target_os = "macos")]
        {
            if let Ok(c) = CString::new(text) {
                unsafe {
                    ffi::pl_window_set_status(self.raw as *mut std::ffi::c_void, c.as_ptr());
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = text;
        }
    }

    pub fn set_displays(
        &self,
        displays: &[crate::ipc::DisplayTabItem],
        pending_index: Option<u32>,
    ) {
        #[cfg(target_os = "macos")]
        {
            let c_titles: Vec<CString> = displays
                .iter()
                .map(|d| {
                    let clean = d.title.replace('\0', "");
                    CString::new(clean).unwrap_or_else(|_| CString::new("屏幕").unwrap())
                })
                .collect();
            let raw_tabs: Vec<RawDisplayTab> = displays
                .iter()
                .zip(c_titles.iter())
                .map(|(d, c_str)| RawDisplayTab {
                    index: d.index as i32,
                    title_utf8: c_str.as_ptr(),
                    is_primary: d.is_primary,
                    is_current: d.current,
                })
                .collect();
            let pending = pending_index.map_or(-1, |idx| idx as i32);
            unsafe {
                ffi::pl_window_set_displays(
                    self.raw as *mut std::ffi::c_void,
                    raw_tabs.as_ptr(),
                    raw_tabs.len() as i32,
                    pending,
                );
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (displays, pending_index);
        }
    }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if self.raw != 0 {
            unsafe {
                ffi::pl_window_destroy(self.raw as *mut std::ffi::c_void);
            }
            self.raw = 0;
        }
    }
}

pub fn poll_gamepads(swap_face_buttons: bool) -> Vec<RawGamepadState> {
    #[cfg(target_os = "macos")]
    {
        let mut buf = [RawGamepadState::default(); 4];
        let n = unsafe { ffi::pl_gamepads_poll(buf.as_mut_ptr(), 4, swap_face_buttons) };
        let count = n.clamp(0, buf.len() as i32) as usize;
        buf[..count].to_vec()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = swap_face_buttons;
        Vec::new()
    }
}

pub fn gamepad_rumble(controller: u16, low_freq: u16, high_freq: u16) {
    #[cfg(target_os = "macos")]
    unsafe {
        ffi::pl_gamepad_rumble(controller, low_freq, high_freq);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (controller, low_freq, high_freq);
    }
}

pub fn gamepad_rumble_triggers(controller: u16, left: u16, right: u16) {
    #[cfg(target_os = "macos")]
    unsafe {
        ffi::pl_gamepad_rumble_triggers(controller, left, right);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (controller, left, right);
    }
}

pub struct VtDecoder {
    raw: usize,
    codec_name: &'static str,
}

unsafe impl Send for VtDecoder {}

impl VtDecoder {
    pub fn open(video_format: i32, width: i32, height: i32, window_handle: usize) -> Result<Self, String> {
        let (codec, name) = if (video_format & 0xF000) != 0 {
            (CODEC_AV1, "av1-videotoolbox")
        } else if (video_format & 0x0F00) != 0 {
            (CODEC_HEVC, "hevc-videotoolbox")
        } else {
            (CODEC_H264, "h264-videotoolbox")
        };
        #[cfg(target_os = "macos")]
        {
            let ptr = unsafe {
                ffi::pl_vt_create(
                    codec,
                    video_format,
                    width,
                    height,
                    window_handle as *mut std::ffi::c_void,
                )
            };
            if ptr.is_null() {
                return Err(format!("failed to create VideoToolbox decoder for {name}"));
            }
            Ok(Self {
                raw: ptr as usize,
                codec_name: name,
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (codec, width, height, window_handle);
            Ok(Self {
                raw: 0,
                codec_name: name,
            })
        }
    }

    pub fn codec_name(&self) -> &'static str {
        self.codec_name
    }

    pub fn backend_name(&self) -> &'static str {
        "videotoolbox"
    }

    pub fn push_param_set(&mut self, kind: i32, data: &[u8]) {
        #[cfg(target_os = "macos")]
        if self.raw != 0 {
            unsafe {
                ffi::pl_vt_push_param_set(
                    self.raw as *mut std::ffi::c_void,
                    kind,
                    data.as_ptr(),
                    data.len(),
                );
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (kind, data);
        }
    }

    pub fn decode_picture(&mut self, data: &[u8]) -> Result<u64, i32> {
        #[cfg(target_os = "macos")]
        {
            if self.raw == 0 {
                return Err(-1);
            }
            let mut total = 0u64;
            let rc = unsafe {
                ffi::pl_vt_decode_picture(
                    self.raw as *mut std::ffi::c_void,
                    data.as_ptr(),
                    data.len(),
                    &mut total,
                )
            };
            if rc == 0 {
                Ok(total)
            } else {
                Err(rc)
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = data;
            Ok(0)
        }
    }

    pub fn decoded_frames(&self) -> u64 {
        #[cfg(target_os = "macos")]
        {
            if self.raw == 0 {
                return 0;
            }
            unsafe { ffi::pl_vt_decoded_frames(self.raw as *mut std::ffi::c_void) }
        }
        #[cfg(not(target_os = "macos"))]
        {
            0
        }
    }

    pub fn flush(&mut self) {
        #[cfg(target_os = "macos")]
        if self.raw != 0 {
            unsafe {
                ffi::pl_vt_flush(self.raw as *mut std::ffi::c_void);
            }
        }
    }
}

impl Drop for VtDecoder {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if self.raw != 0 {
            unsafe {
                ffi::pl_vt_destroy(self.raw as *mut std::ffi::c_void);
            }
            self.raw = 0;
        }
    }
}

#[cfg(target_os = "macos")]
unsafe extern "C" fn audio_pull_trampoline(
    ctx: *mut std::ffi::c_void,
    out_pcm: *mut i16,
    sample_count: u32,
) {
    if ctx.is_null() || out_pcm.is_null() || sample_count == 0 {
        return;
    }
    let ring = &*(ctx as *const Arc<AudioPlayoutRing>);
    let out = std::slice::from_raw_parts_mut(out_pcm, sample_count as usize);
    ring.pop_into(out);
}

pub struct CoreAudioOutput {
    raw: usize,
    pull_ctx: usize,
    sample_rate: u32,
}

unsafe impl Send for CoreAudioOutput {}

impl CoreAudioOutput {
    pub fn open(sample_rate: u32, channels: u32) -> Result<Self, String> {
        #[cfg(target_os = "macos")]
        {
            let ptr = unsafe { ffi::pl_audio_create(sample_rate, channels) };
            if ptr.is_null() {
                return Err("failed to create CoreAudio AudioUnit".into());
            }
            let actual = unsafe { ffi::pl_audio_get_sample_rate(ptr) };
            Ok(Self {
                raw: ptr as usize,
                pull_ctx: 0,
                sample_rate: if actual > 0 { actual } else { sample_rate },
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (sample_rate, channels);
            Err("CoreAudio is only supported on macOS".into())
        }
    }

    pub fn open_pull(
        sample_rate: u32,
        channels: u32,
        ring: Arc<AudioPlayoutRing>,
    ) -> Result<Self, String> {
        #[cfg(target_os = "macos")]
        {
            let boxed = Box::into_raw(Box::new(ring));
            let ptr = unsafe {
                ffi::pl_audio_create_pull(
                    sample_rate,
                    channels,
                    Some(audio_pull_trampoline),
                    boxed as *mut std::ffi::c_void,
                )
            };
            if ptr.is_null() {
                unsafe {
                    drop(Box::from_raw(boxed));
                }
                return Err("failed to create CoreAudio pull AudioUnit".into());
            }
            let actual = unsafe { ffi::pl_audio_get_sample_rate(ptr) };
            Ok(Self {
                raw: ptr as usize,
                pull_ctx: boxed as usize,
                sample_rate: if actual > 0 { actual } else { sample_rate },
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (sample_rate, channels, ring);
            Err("CoreAudio is only supported on macOS".into())
        }
    }

    pub fn actual_sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn take_reopen_requested(&self) -> bool {
        #[cfg(target_os = "macos")]
        if self.raw != 0 {
            return unsafe {
                ffi::pl_audio_take_reopen_requested(self.raw as *mut std::ffi::c_void)
            };
        }
        false
    }

    pub fn play_pcm(&mut self, pcm: &[i16]) -> Result<(), i32> {
        #[cfg(target_os = "macos")]
        if self.raw != 0 && !pcm.is_empty() {
            let rc = unsafe {
                ffi::pl_audio_play_pcm(
                    self.raw as *mut std::ffi::c_void,
                    pcm.as_ptr(),
                    pcm.len() as u32,
                )
            };
            if rc != 0 {
                return Err(rc);
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = pcm;
        }
        Ok(())
    }
}

impl Drop for CoreAudioOutput {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        {
            if self.raw != 0 {
                unsafe {
                    ffi::pl_audio_destroy(self.raw as *mut std::ffi::c_void);
                }
                self.raw = 0;
            }
            if self.pull_ctx != 0 {
                unsafe {
                    drop(Box::from_raw(self.pull_ctx as *mut Arc<AudioPlayoutRing>));
                }
                self.pull_ctx = 0;
            }
        }
    }
}
