use crate::dynlib::DynLib;
use piulink_client_engine::platform::AudioSink;
use serde::Serialize;
use std::ffi::{c_char, c_int, c_void, CString};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub const PULSE_SIMPLE_CANDIDATES: &[&str] = &["libpulse-simple.so.0", "libpulse-simple.so"];

const PA_STREAM_PLAYBACK: c_int = 1;
const PA_SAMPLE_S16LE: c_int = 3;

#[repr(C)]
struct PaSampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct PaBufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

type FnPaSimpleNew = unsafe extern "C" fn(
    *const c_char,        // server
    *const c_char,        // name
    c_int,                // dir
    *const c_char,        // dev
    *const c_char,        // stream_name
    *const PaSampleSpec,  // ss
    *const c_void,        // map
    *const PaBufferAttr,  // attr
    *mut c_int,           // error
) -> *mut c_void;
type FnPaSimpleWrite = unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int;
type FnPaSimpleDrain = unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int;
type FnPaSimpleFree = unsafe extern "C" fn(*mut c_void);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioProbeReport {
    pub pulse_simple_loaded: bool,
    pub soname: Option<String>,
    pub error: Option<String>,
}

struct PulseSimpleApi {
    _lib: DynLib,
    pa_simple_new: FnPaSimpleNew,
    pa_simple_write: FnPaSimpleWrite,
    pa_simple_drain: FnPaSimpleDrain,
    pa_simple_free: FnPaSimpleFree,
}

impl PulseSimpleApi {
    fn load() -> Result<Self, String> {
        let lib = DynLib::open_first(PULSE_SIMPLE_CANDIDATES)?;
        unsafe {
            Ok(Self {
                pa_simple_new: lib.symbol("pa_simple_new")?,
                pa_simple_write: lib.symbol("pa_simple_write")?,
                pa_simple_drain: lib.symbol("pa_simple_drain")?,
                pa_simple_free: lib.symbol("pa_simple_free")?,
                _lib: lib,
            })
        }
    }
}

pub fn probe_pulse_audio() -> AudioProbeReport {
    match PulseSimpleApi::load() {
        Ok(api) => AudioProbeReport {
            pulse_simple_loaded: true,
            soname: Some(api._lib.name().to_string()),
            error: None,
        },
        Err(err) => AudioProbeReport {
            pulse_simple_loaded: false,
            soname: None,
            error: Some(err),
        },
    }
}

pub struct PulseAudioSink {
    api: PulseSimpleApi,
    handle: *mut c_void,
    frames_played: Arc<AtomicU64>,
}

unsafe impl Send for PulseAudioSink {}

impl PulseAudioSink {
    pub fn open(
        sample_rate: u32,
        channels: u8,
        frames_played: Arc<AtomicU64>,
    ) -> Result<Self, String> {
        let api = PulseSimpleApi::load()?;
        let app_name = CString::new("PiuLink").unwrap();
        let stream_name = CString::new("PiuLink Stream Audio").unwrap();
        let spec = PaSampleSpec {
            format: PA_SAMPLE_S16LE,
            rate: sample_rate.max(8000),
            channels: channels.clamp(1, 8),
        };
        // ~30ms low-latency playback buffer
        let bytes_per_sec = spec.rate as usize * usize::from(spec.channels) * 2;
        let tlength = ((bytes_per_sec * 30) / 1000).max(1920) as u32;
        let attr = PaBufferAttr {
            maxlength: u32::MAX,
            tlength,
            prebuf: u32::MAX,
            minreq: u32::MAX,
            fragsize: u32::MAX,
        };
        let mut err: c_int = 0;
        let handle = unsafe {
            (api.pa_simple_new)(
                null(),
                app_name.as_ptr(),
                PA_STREAM_PLAYBACK,
                null(),
                stream_name.as_ptr(),
                &spec,
                null(),
                &attr,
                &mut err,
            )
        };
        if handle.is_null() {
            return Err(format!("pa_simple_new failed with error code {err}"));
        }
        Ok(Self {
            api,
            handle,
            frames_played,
        })
    }
}

impl AudioSink for PulseAudioSink {
    fn play_sample(&mut self, pcm: &[i16]) {
        if pcm.is_empty() || self.handle.is_null() {
            return;
        }
        let mut err: c_int = 0;
        let rc = unsafe {
            (self.api.pa_simple_write)(
                self.handle,
                pcm.as_ptr() as *const c_void,
                std::mem::size_of_val(pcm),
                &mut err,
            )
        };
        if rc >= 0 {
            self.frames_played.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Drop for PulseAudioSink {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            let mut err: c_int = 0;
            unsafe {
                let _ = (self.api.pa_simple_drain)(self.handle, &mut err);
                (self.api.pa_simple_free)(self.handle);
            }
            self.handle = null_mut();
        }
    }
}

/// Headless / fallback audio sink that counts decoded PCM packets without opening an audio device.
pub struct CountingAudioSink {
    frames_played: Arc<AtomicU64>,
}

impl CountingAudioSink {
    pub fn new(frames_played: Arc<AtomicU64>) -> Self {
        Self { frames_played }
    }
}

impl AudioSink for CountingAudioSink {
    fn play_sample(&mut self, pcm: &[i16]) {
        if !pcm.is_empty() {
            self.frames_played.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counting_audio_sink_tracks_packets() {
        let counter = Arc::new(AtomicU64::new(0));
        let mut sink = CountingAudioSink::new(Arc::clone(&counter));
        sink.play_sample(&[0i16; 480]);
        sink.play_sample(&[]);
        sink.play_sample(&[1i16; 480]);
        assert_eq!(counter.load(Ordering::Relaxed), 2);
    }
}
