use crate::dynlib::DynLib;
use piulink_client_engine::platform::AudioSink;
use serde::Serialize;
use std::ffi::{c_char, c_int, c_void, CString};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const PULSE_SIMPLE_CANDIDATES: &[&str] = &["libpulse-simple.so.0", "libpulse-simple.so"];

const PA_STREAM_PLAYBACK: c_int = 1;
const PA_SAMPLE_S16LE: c_int = 3;
const MAX_QUEUED_LATENCY_USEC: u64 = 120_000;
const LATENCY_FLUSH_COOLDOWN: Duration = Duration::from_millis(250);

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
type FnPaSimpleGetLatency = unsafe extern "C" fn(*mut c_void, *mut c_int) -> u64;
type FnPaSimpleFlush = unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int;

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
    _pa_simple_drain: Option<FnPaSimpleDrain>,
    pa_simple_free: FnPaSimpleFree,
    pa_simple_get_latency: Option<FnPaSimpleGetLatency>,
    pa_simple_flush: Option<FnPaSimpleFlush>,
}

impl PulseSimpleApi {
    fn load() -> Result<Self, String> {
        let lib = DynLib::open_first(PULSE_SIMPLE_CANDIDATES)?;
        unsafe {
            Ok(Self {
                pa_simple_new: lib.symbol("pa_simple_new")?,
                pa_simple_write: lib.symbol("pa_simple_write")?,
                _pa_simple_drain: lib.symbol("pa_simple_drain").ok(),
                pa_simple_free: lib.symbol("pa_simple_free")?,
                pa_simple_get_latency: lib.symbol("pa_simple_get_latency").ok(),
                pa_simple_flush: lib.symbol("pa_simple_flush").ok(),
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

fn compute_buffer_attr(spec: &PaSampleSpec) -> PaBufferAttr {
    // ~30ms low-latency target buffer with ~90ms hard ceiling instead of u32::MAX (4MB / 21.8s)
    let bytes_per_sec = spec.rate as usize * usize::from(spec.channels) * 2;
    let tlength = ((bytes_per_sec * 30) / 1000).max(1920) as u32;
    let maxlength = ((bytes_per_sec * 90) / 1000).max(tlength as usize * 3) as u32;
    PaBufferAttr {
        maxlength,
        tlength,
        prebuf: u32::MAX,
        minreq: u32::MAX,
        fragsize: u32::MAX,
    }
}

fn should_flush_excess_latency(
    latency_usec: u64,
    err: c_int,
    now: Instant,
    last_flush: &mut Option<Instant>,
) -> bool {
    if err != 0 || latency_usec == u64::MAX || latency_usec <= MAX_QUEUED_LATENCY_USEC {
        return false;
    }
    if last_flush.map_or(false, |prev| {
        now.saturating_duration_since(prev) < LATENCY_FLUSH_COOLDOWN
    }) {
        return false;
    }
    *last_flush = Some(now);
    true
}

pub struct PulseAudioSink {
    api: PulseSimpleApi,
    handle: *mut c_void,
    frames_played: Arc<AtomicU64>,
    muted: Arc<AtomicBool>,
    last_latency_flush: Option<Instant>,
}

unsafe impl Send for PulseAudioSink {}

impl PulseAudioSink {
    pub fn open(
        sample_rate: u32,
        channels: u8,
        frames_played: Arc<AtomicU64>,
        muted: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let api = PulseSimpleApi::load()?;
        let app_name = CString::new("PiuLink").unwrap();
        let stream_name = CString::new("PiuLink Stream Audio").unwrap();
        let spec = PaSampleSpec {
            format: PA_SAMPLE_S16LE,
            rate: sample_rate.max(8000),
            channels: channels.clamp(1, 8),
        };
        let attr = compute_buffer_attr(&spec);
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
            muted,
            last_latency_flush: None,
        })
    }
}

impl AudioSink for PulseAudioSink {
    fn play_sample(&mut self, pcm: &[i16]) {
        if pcm.is_empty() || self.handle.is_null() {
            return;
        }
        if self.muted.load(Ordering::Acquire) {
            self.frames_played.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if let (Some(get_latency), Some(flush_fn)) =
            (self.api.pa_simple_get_latency, self.api.pa_simple_flush)
        {
            let now = Instant::now();
            if self.last_latency_flush.map_or(true, |prev| {
                now.saturating_duration_since(prev) >= LATENCY_FLUSH_COOLDOWN
            }) {
                let mut lat_err: c_int = 0;
                let latency = unsafe { get_latency(self.handle, &mut lat_err) };
                if should_flush_excess_latency(
                    latency,
                    lat_err,
                    now,
                    &mut self.last_latency_flush,
                ) {
                    let mut flush_err: c_int = 0;
                    unsafe {
                        let _ = flush_fn(self.handle, &mut flush_err);
                    }
                }
            }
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
            unsafe {
                if let Some(flush_fn) = self.api.pa_simple_flush {
                    let mut err: c_int = 0;
                    let _ = flush_fn(self.handle, &mut err);
                }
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

    #[test]
    fn pulse_buffer_attr_caps_maxlength_to_90ms_or_3x_tlength() {
        let stereo_48k = PaSampleSpec {
            format: PA_SAMPLE_S16LE,
            rate: 48_000,
            channels: 2,
        };
        let attr = compute_buffer_attr(&stereo_48k);
        assert_eq!(attr.tlength, 5_760); // 30ms @ 192,000 B/s
        assert_eq!(attr.maxlength, 17_280); // 90ms @ 192,000 B/s
        assert_ne!(attr.maxlength, u32::MAX);

        let mono_8k = PaSampleSpec {
            format: PA_SAMPLE_S16LE,
            rate: 8_000,
            channels: 1,
        };
        let low_attr = compute_buffer_attr(&mono_8k);
        assert_eq!(low_attr.tlength, 1_920);
        assert_eq!(low_attr.maxlength, 1_920 * 3);
    }

    #[test]
    fn excess_latency_flush_policy_enforces_threshold_error_guard_and_cooldown() {
        let t0 = Instant::now();
        let mut last_flush = None;

        // At or below 120ms, or error/sentinel return: never flushes.
        assert!(!should_flush_excess_latency(120_000, 0, t0, &mut last_flush));
        assert!(!should_flush_excess_latency(u64::MAX, 0, t0, &mut last_flush));
        assert!(!should_flush_excess_latency(200_000, -1, t0, &mut last_flush));
        assert!(last_flush.is_none());

        // Above 120ms: flushes once and arms cooldown.
        assert!(should_flush_excess_latency(120_001, 0, t0, &mut last_flush));
        assert_eq!(last_flush, Some(t0));
        assert!(!should_flush_excess_latency(
            180_000,
            0,
            t0 + LATENCY_FLUSH_COOLDOWN - Duration::from_millis(1),
            &mut last_flush,
        ));
        assert!(should_flush_excess_latency(
            180_000,
            0,
            t0 + LATENCY_FLUSH_COOLDOWN,
            &mut last_flush,
        ));
    }
}
