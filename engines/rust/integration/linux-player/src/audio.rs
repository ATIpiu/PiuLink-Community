use crate::dynlib::DynLib;
use piulink_client_engine::{
    platform::AudioSink,
    playout_ring::{AudioPlayoutRing, PlayoutProfile},
};
use serde::Serialize;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const PULSE_SIMPLE_CANDIDATES: &[&str] = &["libpulse-simple.so.0", "libpulse-simple.so"];

const PA_STREAM_PLAYBACK: c_int = 1;
const PA_SAMPLE_S16LE: c_int = 3;
const PA_CHANNELS_MAX: usize = 32;

const PA_CHANNEL_POSITION_INVALID: c_int = -1;
const PA_CHANNEL_POSITION_MONO: c_int = 0;
const PA_CHANNEL_POSITION_FRONT_LEFT: c_int = 1;
const PA_CHANNEL_POSITION_FRONT_RIGHT: c_int = 2;
const PA_CHANNEL_POSITION_FRONT_CENTER: c_int = 3;
const PA_CHANNEL_POSITION_REAR_LEFT: c_int = 5;
const PA_CHANNEL_POSITION_REAR_RIGHT: c_int = 6;
const PA_CHANNEL_POSITION_LFE: c_int = 7;
const PA_CHANNEL_POSITION_SIDE_LEFT: c_int = 10;
const PA_CHANNEL_POSITION_SIDE_RIGHT: c_int = 11;

const REOPEN_BACKOFF_INITIAL: Duration = Duration::from_millis(250);
const REOPEN_BACKOFF_MAX: Duration = Duration::from_secs(5);
const PLAYBACK_SLICE_MS: usize = 10;

#[repr(C)]
#[derive(Clone, Copy)]
struct PaSampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PaChannelMap {
    channels: u8,
    map: [c_int; PA_CHANNELS_MAX],
}

#[repr(C)]
#[derive(Clone, Copy)]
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
    *const PaChannelMap,  // map
    *const PaBufferAttr,  // attr
    *mut c_int,           // error
) -> *mut c_void;
type FnPaSimpleWrite = unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int;
type FnPaSimpleDrain = unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int;
type FnPaSimpleFree = unsafe extern "C" fn(*mut c_void);
type FnPaSimpleGetLatency = unsafe extern "C" fn(*mut c_void, *mut c_int) -> u64;
type FnPaSimpleFlush = unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int;
type FnPaStrerror = unsafe extern "C" fn(c_int) -> *const c_char;

pub const PULSE_CORE_CANDIDATES: &[&str] = &["libpulse.so.0", "libpulse.so"];

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioProbeReport {
    pub pulse_simple_loaded: bool,
    pub soname: Option<String>,
    pub error: Option<String>,
}

struct PulseSimpleApi {
    _lib: DynLib,
    _pulse_lib: Option<DynLib>,
    pa_simple_new: FnPaSimpleNew,
    pa_simple_write: FnPaSimpleWrite,
    _pa_simple_drain: Option<FnPaSimpleDrain>,
    pa_simple_free: FnPaSimpleFree,
    _pa_simple_get_latency: Option<FnPaSimpleGetLatency>,
    pa_simple_flush: Option<FnPaSimpleFlush>,
    pa_strerror: Option<FnPaStrerror>,
}

unsafe impl Send for PulseSimpleApi {}

impl PulseSimpleApi {
    fn load() -> Result<Self, String> {
        let lib = DynLib::open_first(PULSE_SIMPLE_CANDIDATES)?;
        let (pulse_lib, pa_strerror) = match unsafe { lib.symbol::<FnPaStrerror>("pa_strerror") } {
            Ok(sym) => (None, Some(sym)),
            Err(_) => match DynLib::open_first(PULSE_CORE_CANDIDATES) {
                Ok(pl) => {
                    let sym = unsafe { pl.symbol::<FnPaStrerror>("pa_strerror").ok() };
                    (Some(pl), sym)
                }
                Err(_) => (None, None),
            },
        };
        unsafe {
            Ok(Self {
                pa_simple_new: lib.symbol("pa_simple_new")?,
                pa_simple_write: lib.symbol("pa_simple_write")?,
                _pa_simple_drain: lib.symbol("pa_simple_drain").ok(),
                pa_simple_free: lib.symbol("pa_simple_free")?,
                _pa_simple_get_latency: lib.symbol("pa_simple_get_latency").ok(),
                pa_simple_flush: lib.symbol("pa_simple_flush").ok(),
                pa_strerror,
                _pulse_lib: pulse_lib,
                _lib: lib,
            })
        }
    }

    fn format_error(&self, err: c_int) -> String {
        if let Some(strerror_fn) = self.pa_strerror {
            let ptr = unsafe { strerror_fn(err) };
            if !ptr.is_null() {
                let msg = unsafe { CStr::from_ptr(ptr) }.to_string_lossy();
                return format!("code {err} ({msg})");
            }
        }
        format!("code {err}")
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

fn build_channel_map(channels: u8) -> Option<PaChannelMap> {
    let mut map = [PA_CHANNEL_POSITION_INVALID; PA_CHANNELS_MAX];
    match channels {
        1 => {
            map[0] = PA_CHANNEL_POSITION_MONO;
        }
        2 => {
            map[0] = PA_CHANNEL_POSITION_FRONT_LEFT;
            map[1] = PA_CHANNEL_POSITION_FRONT_RIGHT;
        }
        6 => {
            // 5.1 WAVEEX / Moonlight decoded order: FL, FR, FC, LFE, RL, RR
            map[0] = PA_CHANNEL_POSITION_FRONT_LEFT;
            map[1] = PA_CHANNEL_POSITION_FRONT_RIGHT;
            map[2] = PA_CHANNEL_POSITION_FRONT_CENTER;
            map[3] = PA_CHANNEL_POSITION_LFE;
            map[4] = PA_CHANNEL_POSITION_REAR_LEFT;
            map[5] = PA_CHANNEL_POSITION_REAR_RIGHT;
        }
        8 => {
            // 7.1 WAVEEX / Moonlight decoded order: FL, FR, FC, LFE, RL, RR, SL, SR
            map[0] = PA_CHANNEL_POSITION_FRONT_LEFT;
            map[1] = PA_CHANNEL_POSITION_FRONT_RIGHT;
            map[2] = PA_CHANNEL_POSITION_FRONT_CENTER;
            map[3] = PA_CHANNEL_POSITION_LFE;
            map[4] = PA_CHANNEL_POSITION_REAR_LEFT;
            map[5] = PA_CHANNEL_POSITION_REAR_RIGHT;
            map[6] = PA_CHANNEL_POSITION_SIDE_LEFT;
            map[7] = PA_CHANNEL_POSITION_SIDE_RIGHT;
        }
        _ => return None,
    }
    Some(PaChannelMap { channels, map })
}

fn next_reopen_backoff(current: Duration) -> Duration {
    (current * 2).min(REOPEN_BACKOFF_MAX)
}

unsafe fn open_pa_stream(
    api: &PulseSimpleApi,
    app_name: &CStr,
    stream_name: &CStr,
    spec: &PaSampleSpec,
    channel_map: Option<&PaChannelMap>,
    attr: &PaBufferAttr,
    err: &mut c_int,
) -> *mut c_void {
    *err = 0;
    let map_ptr = channel_map.map_or(null(), |m| m as *const PaChannelMap);
    (api.pa_simple_new)(
        null(),
        app_name.as_ptr(),
        PA_STREAM_PLAYBACK,
        null(),
        stream_name.as_ptr(),
        spec,
        map_ptr,
        attr,
        err,
    )
}

struct SendPtr(*mut c_void);
unsafe impl Send for SendPtr {}

pub struct PulseAudioSink {
    ring: Arc<AudioPlayoutRing>,
    frames_played: Arc<AtomicU64>,
    muted: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    wake: Arc<(Mutex<()>, Condvar)>,
    worker: Option<JoinHandle<()>>,
}

impl PulseAudioSink {
    pub fn open(
        sample_rate: u32,
        channels: u8,
        frames_played: Arc<AtomicU64>,
        muted: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        let api = PulseSimpleApi::load()?;
        let app_name = c"PiuLink";
        let stream_name = c"PiuLink Stream Audio";
        let rate = sample_rate.max(8000);
        let ch = channels.clamp(1, 8);
        let spec = PaSampleSpec {
            format: PA_SAMPLE_S16LE,
            rate,
            channels: ch,
        };
        let channel_map = build_channel_map(ch);
        let attr = compute_buffer_attr(&spec);
        let mut err: c_int = 0;
        let handle = unsafe {
            open_pa_stream(
                &api,
                app_name,
                stream_name,
                &spec,
                channel_map.as_ref(),
                &attr,
                &mut err,
            )
        };
        if handle.is_null() {
            eprintln!(
                "piulink-linux-player: initial PulseAudio stream open failed ({}); starting in reconnect mode",
                api.format_error(err)
            );
        }

        let ring = Arc::new(AudioPlayoutRing::with_profile(
            rate,
            rate,
            usize::from(ch),
            PlayoutProfile::LowLatencyWired,
        ));
        let stop = Arc::new(AtomicBool::new(false));
        let wake = Arc::new((Mutex::new(()), Condvar::new()));
        let worker_ring = Arc::clone(&ring);
        let worker_muted = Arc::clone(&muted);
        let worker_stop = Arc::clone(&stop);
        let worker_wake = Arc::clone(&wake);
        let initial_handle = SendPtr(handle);
        let slice_samples =
            ((rate as usize * PLAYBACK_SLICE_MS) / 1000).max(1) * usize::from(ch);

        let pa_free_on_spawn_err = api.pa_simple_free;
        let worker = thread::Builder::new()
            .name("piulink-pulse-playback".to_string())
            .spawn(move || {
                let initial_handle = initial_handle;
                let mut handle = initial_handle.0;
                let mut backoff = REOPEN_BACKOFF_INITIAL;
                let mut next_retry = if handle.is_null() {
                    Instant::now() + backoff
                } else {
                    Instant::now()
                };
                let mut slice_buf = vec![0i16; slice_samples];

                while !worker_stop.load(Ordering::Acquire) {
                    if worker_muted.load(Ordering::Acquire) {
                        worker_ring.reset_mute();
                        if let Ok(guard) = worker_wake.0.lock() {
                            let _ = worker_wake.1.wait_timeout(guard, Duration::from_millis(25));
                        }
                        continue;
                    }

                    if handle.is_null() {
                        let now = Instant::now();
                        if now < next_retry {
                            let wait = (next_retry - now).min(Duration::from_millis(50));
                            if let Ok(guard) = worker_wake.0.lock() {
                                let _ = worker_wake.1.wait_timeout(guard, wait);
                            }
                            continue;
                        }
                        let mut open_err: c_int = 0;
                        handle = unsafe {
                            open_pa_stream(
                                &api,
                                app_name,
                                stream_name,
                                &spec,
                                channel_map.as_ref(),
                                &attr,
                                &mut open_err,
                            )
                        };
                        if handle.is_null() {
                            eprintln!(
                                "piulink-linux-player: PulseAudio reconnect failed ({})",
                                api.format_error(open_err)
                            );
                            backoff = next_reopen_backoff(backoff);
                            next_retry = Instant::now() + backoff;
                            continue;
                        }
                    }

                    if worker_ring.available_samples() < slice_samples && !worker_ring.is_primed() {
                        if let Ok(guard) = worker_wake.0.lock() {
                            let _ = worker_wake.1.wait_timeout(guard, Duration::from_millis(10));
                        }
                        continue;
                    }

                    worker_ring.pop_into(&mut slice_buf);
                    let mut write_err: c_int = 0;
                    let rc = unsafe {
                        (api.pa_simple_write)(
                            handle,
                            slice_buf.as_ptr() as *const c_void,
                            std::mem::size_of_val(slice_buf.as_slice()),
                            &mut write_err,
                        )
                    };
                    if rc < 0 {
                        eprintln!(
                            "piulink-linux-player: pa_simple_write failed ({}); closing handle for backoff retry",
                            api.format_error(write_err)
                        );
                        unsafe {
                            (api.pa_simple_free)(handle);
                        }
                        handle = null_mut();
                        backoff = next_reopen_backoff(backoff);
                        next_retry = Instant::now() + backoff;
                    } else {
                        backoff = REOPEN_BACKOFF_INITIAL;
                    }
                }

                if !handle.is_null() {
                    unsafe {
                        if let Some(flush_fn) = api.pa_simple_flush {
                            let mut flush_err: c_int = 0;
                            if flush_fn(handle, &mut flush_err) < 0 {
                                eprintln!(
                                    "piulink-linux-player: pa_simple_flush failed ({})",
                                    api.format_error(flush_err)
                                );
                            }
                        }
                        (api.pa_simple_free)(handle);
                    }
                }
            })
            .map_err(|e| {
                if !handle.is_null() {
                    unsafe {
                        pa_free_on_spawn_err(handle);
                    }
                }
                format!("failed to spawn pulse playback thread: {e}")
            })?;

        Ok(Self {
            ring,
            frames_played,
            muted,
            stop,
            wake,
            worker: Some(worker),
        })
    }

    pub fn clear(&self) {
        self.ring.clear();
    }
}

impl AudioSink for PulseAudioSink {
    fn play_sample(&mut self, pcm: &[i16]) {
        if pcm.is_empty() {
            return;
        }
        if self.muted.load(Ordering::Acquire) {
            self.ring.reset_mute();
            self.frames_played.fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.ring.push(pcm);
        self.wake.1.notify_one();
        self.frames_played.fetch_add(1, Ordering::Relaxed);
    }
}

impl Drop for PulseAudioSink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.wake.1.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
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
    fn pulse_channel_map_covers_surround_layouts() {
        let m6 = build_channel_map(6).expect("5.1 channel map");
        assert_eq!(m6.channels, 6);
        assert_eq!(m6.map[2], PA_CHANNEL_POSITION_FRONT_CENTER);
        assert_eq!(m6.map[3], PA_CHANNEL_POSITION_LFE);

        let m8 = build_channel_map(8).expect("7.1 channel map");
        assert_eq!(m8.channels, 8);
        assert_eq!(m8.map[6], PA_CHANNEL_POSITION_SIDE_LEFT);
        assert_eq!(m8.map[7], PA_CHANNEL_POSITION_SIDE_RIGHT);

        assert!(build_channel_map(3).is_none());
    }

    #[test]
    fn reopen_backoff_grows_from_250ms_to_5s() {
        assert_eq!(
            next_reopen_backoff(Duration::from_millis(250)),
            Duration::from_millis(500)
        );
        assert_eq!(
            next_reopen_backoff(Duration::from_secs(3)),
            Duration::from_secs(5)
        );
        assert_eq!(
            next_reopen_backoff(Duration::from_secs(5)),
            Duration::from_secs(5)
        );
    }
}
