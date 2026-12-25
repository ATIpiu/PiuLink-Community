use crate::audio_exclude::{ExcludePoller, ExcludeState};
use crate::wasapi;
use anyhow::{bail, Context, Result};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Condvar, Mutex,
};
use std::time::{Duration, Instant};
use windows::core::{implement, Owned, GUID, PCWSTR};
use windows::Win32::{
    Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
    Foundation::{HANDLE, PROPERTYKEY},
    Media::Audio::*,
    System::{
        Com::StructuredStorage::{PropVariantClear, PropVariantToStringAlloc},
        Com::*,
        Threading::CreateEventW,
    },
};

const IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const RETRY_DELAY: Duration = Duration::from_millis(250);
const EXCLUDE_POLL_INTERVAL: Duration = Duration::from_secs(2);
const HEALTH_LOG_INTERVAL: Duration = Duration::from_secs(10);

fn format_description(format: WAVEFORMATEXTENSIBLE) -> String {
    let subtype = format.SubFormat;
    let sample = match subtype {
        IEEE_FLOAT => "F",
        PCM => "S",
        _ => "UNKNOWN",
    };
    let bits = unsafe { format.Samples.wValidBitsPerSample };
    let rate = format.Format.nSamplesPerSec;
    let speakers = match format.dwChannelMask {
        0x003 => "2.0",
        0x03f => "5.1",
        0x60f => "5.1 (sidespeakers)",
        0x63f => "7.1",
        _ => {
            let channels = format.Format.nChannels;
            return format!("{sample}{bits} {rate} {channels} channels (unrecognized)");
        }
    };
    format!("{sample}{bits} {rate} {speakers}")
}

#[implement(IMMNotificationClient)]
struct Notifications {
    changed: Arc<AtomicBool>,
    preferred_sink_active: Arc<AtomicBool>,
}

#[allow(non_snake_case)]
impl IMMNotificationClient_Impl for Notifications_Impl {
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender
            && role == eConsole
            && !self.preferred_sink_active.load(Ordering::Acquire)
        {
            self.changed.store(true, Ordering::Release);
        }
        Ok(())
    }
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

struct Monitor {
    devices: IMMDeviceEnumerator,
    callback: IMMNotificationClient,
    changed: Arc<AtomicBool>,
    preferred_sink_active: Arc<AtomicBool>,
    preferred_sink: Option<String>,
}
impl Monitor {
    fn new(preferred_sink: Option<String>) -> Result<Self> {
        let devices: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let changed = Arc::new(AtomicBool::new(false));
        let preferred_sink_active = Arc::new(AtomicBool::new(
            preferred_sink
                .as_deref()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty()),
        ));
        let callback: IMMNotificationClient = Notifications {
            changed: changed.clone(),
            preferred_sink_active: preferred_sink_active.clone(),
        }
        .into();
        unsafe {
            devices.RegisterEndpointNotificationCallback(&callback)?;
        }
        Ok(Self {
            devices,
            callback,
            changed,
            preferred_sink_active,
            preferred_sink,
        })
    }
    fn current(&self) -> Result<(IMMDevice, Vec<u16>)> {
        let endpoint = if let Some(target) = self
            .preferred_sink
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match self.find_by_name_or_id(target)? {
                Some(dev) => {
                    self.preferred_sink_active.store(true, Ordering::Release);
                    dev
                }
                None => {
                    let was_active = self.preferred_sink_active.swap(false, Ordering::AcqRel);
                    if std::env::var("PIULINK_AUDIO_STRICT_SINK")
                        .ok()
                        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE"))
                    {
                        bail!("preferred audio sink '{target}' is disconnected (strict mode)");
                    }
                    if was_active {
                        eprintln!(
                            "Audio: preferred sink '{target}' unavailable; falling back to system default render endpoint"
                        );
                    }
                    unsafe { self.devices.GetDefaultAudioEndpoint(eRender, eConsole)? }
                }
            }
        } else {
            self.preferred_sink_active.store(false, Ordering::Release);
            unsafe { self.devices.GetDefaultAudioEndpoint(eRender, eConsole)? }
        };
        let id = unsafe { endpoint.GetId()? };
        let name = unsafe { id.as_wide().to_vec() };
        unsafe {
            CoTaskMemFree(Some(id.as_ptr().cast()));
        }
        Ok((endpoint, name))
    }

    fn find_by_name_or_id(&self, target: &str) -> Result<Option<IMMDevice>> {
        let target_lower = target.to_ascii_lowercase();
        let list = unsafe { self.devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)? };
        let count = unsafe { list.GetCount()? };
        let mut partial: Option<IMMDevice> = None;
        for i in 0..count {
            let Ok(dev) = (unsafe { list.Item(i) }) else {
                continue;
            };
            if let Ok(id_pw) = unsafe { dev.GetId() } {
                let id_str = unsafe { id_pw.to_string().unwrap_or_default() };
                unsafe {
                    CoTaskMemFree(Some(id_pw.as_ptr().cast()));
                }
                if id_str.eq_ignore_ascii_case(target) {
                    return Ok(Some(dev));
                }
            }
            if let Ok(store) = unsafe { dev.OpenPropertyStore(STGM_READ) } {
                if let Ok(mut prop) = unsafe { store.GetValue(&PKEY_Device_FriendlyName) } {
                    let friendly = if let Ok(pw) = unsafe { PropVariantToStringAlloc(&prop) } {
                        let friendly = unsafe { pw.to_string().unwrap_or_default() };
                        unsafe {
                            CoTaskMemFree(Some(pw.as_ptr().cast()));
                        }
                        Some(friendly)
                    } else {
                        None
                    };
                    unsafe {
                        let _ = PropVariantClear(&mut prop);
                    }
                    if let Some(friendly) = friendly {
                        if friendly.eq_ignore_ascii_case(target) {
                            return Ok(Some(dev));
                        }
                        if partial.is_none() && friendly.to_ascii_lowercase().contains(&target_lower) {
                            partial = Some(dev);
                        }
                    }
                }
            }
        }
        Ok(partial)
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .devices
                .UnregisterEndpointNotificationCallback(&self.callback);
        }
    }
}

/// Companion silent shared-mode render stream that keeps the Windows audio
/// engine clocking a loopback endpoint even when no application is playing audio.
struct SilentRenderKeepalive {
    client: IAudioClient,
    _render: IAudioRenderClient,
}

impl SilentRenderKeepalive {
    fn open(endpoint: &IMMDevice) -> Option<Self> {
        let client: IAudioClient = unsafe { endpoint.Activate(CLSCTX_ALL, None) }.ok()?;
        let mix = unsafe { client.GetMixFormat() }.ok()?;
        let init_res = unsafe {
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 0, 0, mix, None)
        };
        unsafe {
            CoTaskMemFree(Some(mix.cast()));
        }
        init_res.ok()?;
        let frames = unsafe { client.GetBufferSize() }.ok()?;
        let render: IAudioRenderClient = unsafe { client.GetService() }.ok()?;
        unsafe {
            let _ = render.GetBuffer(frames).ok()?;
            render
                .ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
                .ok()?;
            client.Start().ok()?;
        }
        Some(Self {
            client,
            _render: render,
        })
    }
}

impl Drop for SilentRenderKeepalive {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct HealthCounters {
    discontinuities: u64,
    overflows: u64,
    zero_fill_injections: u64,
    stale_partial_fades: u64,
    timeout_skips: u64,
}

impl HealthCounters {
    fn record(&mut self, event: u32) {
        match event {
            wasapi::REPORT_DISCONTINUITY => self.discontinuities += 1,
            wasapi::REPORT_OVERFLOW => self.overflows += 1,
            wasapi::REPORT_ZERO_FILL => self.zero_fill_injections += 1,
            wasapi::REPORT_STALE_PARTIAL_FADE => self.stale_partial_fades += 1,
            wasapi::REPORT_TIMEOUT_SKIP => self.timeout_skips += 1,
            _ => (),
        }
    }

    fn any_nonzero(&self) -> bool {
        self.discontinuities != 0
            || self.overflows != 0
            || self.zero_fill_injections != 0
            || self.stale_partial_fades != 0
            || self.timeout_skips != 0
    }
}

struct Capture {
    id: Vec<u16>,
    excluded_pid: Option<u32>,
    capture_channels: u8,
    client: IAudioClient,
    input: IAudioCaptureClient,
    _keepalive: Option<SilentRenderKeepalive>,
    pcm: Vec<f32>,
    scratch: Vec<f32>,
    used: usize,
    read_state: wasapi::ReadState,
    health_total: HealthCounters,
    health_interval: HealthCounters,
    last_health_log: Instant,
    event: Owned<HANDLE>,
}

fn upmix_stereo_to_surround(stereo: &[f32], output_channels: usize, out: &mut [f32]) {
    out.fill(0.);
    if output_channels < 2 {
        return;
    }
    let frames = (stereo.len() / 2).min(out.len() / output_channels);
    for i in 0..frames {
        let base = i * output_channels;
        out[base] = stereo[i * 2];
        out[base + 1] = stereo[i * 2 + 1];
    }
}

impl Capture {
    fn open(endpoint: IMMDevice, id: Vec<u16>, count: u8, samples: usize) -> Result<Self> {
        match Self::open_with_channels(&endpoint, id.clone(), count, samples) {
            Ok(capture) => Ok(capture),
            Err(primary_err) if count > 2 => {
                eprintln!(
                    "Audio: {count}-channel WASAPI loopback unsupported by endpoint ({primary_err:#}); falling back to 2-channel loopback with surround upmix"
                );
                Self::open_with_channels(&endpoint, id, 2, samples)
            }
            Err(err) => Err(err),
        }
    }

    fn open_with_channels(
        endpoint: &IMMDevice,
        id: Vec<u16>,
        count: u8,
        samples: usize,
    ) -> Result<Self> {
        let event = unsafe { Owned::new(CreateEventW(None, false, false, None)?) };
        let client: IAudioClient = unsafe { endpoint.Activate(CLSCTX_ALL, None) }?;
        let channels = usize::from(count);
        let mut mask = match channels {
            2 => 3,
            6 => 0x3f,
            8 => 0x63f,
            _ => bail!("unsupported WASAPI speaker count"),
        };
        unsafe {
            let mix = client.GetMixFormat()?;
            if (*mix).nChannels == u16::from(count)
                && (*mix).wFormatTag == 0xfffe
                && (*mix).cbSize >= 22
            {
                mask = (*mix.cast::<WAVEFORMATEXTENSIBLE>()).dwChannelMask;
            }
            CoTaskMemFree(Some(mix.cast()));
        }
        let format = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: 0xfffe,
                nChannels: count.into(),
                nSamplesPerSec: 48000,
                nAvgBytesPerSec: 48000 * 4 * u32::from(count),
                nBlockAlign: 4 * u16::from(count),
                wBitsPerSample: 32,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: 32,
            },
            dwChannelMask: mask,
            SubFormat: IEEE_FLOAT,
        };
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                0,
                0,
                &format.Format,
                None,
            )
        }
        .context("WASAPI loopback")?;
        unsafe { client.SetEventHandle(*event) }.context("WASAPI capture event")?;
        let input: IAudioCaptureClient = unsafe { client.GetService() }?;
        let capacity =
            wasapi::buffer_capacity(unsafe { client.GetBufferSize()? } as usize, samples, channels);
        let pcm = vec![0.; capacity];
        let keepalive = SilentRenderKeepalive::open(endpoint);
        unsafe {
            client.Start()?;
        }
        eprintln!(
            "Audio: WASAPI event-driven loopback {} (silent_keepalive={})",
            format_description(format),
            keepalive.is_some()
        );
        Ok(Self {
            id,
            excluded_pid: None,
            capture_channels: count,
            client,
            input,
            _keepalive: keepalive,
            pcm,
            scratch: vec![0.; samples * channels],
            used: 0,
            read_state: wasapi::ReadState::default(),
            health_total: HealthCounters::default(),
            health_interval: HealthCounters::default(),
            last_health_log: Instant::now(),
            event,
        })
    }

    fn open_excluding_pid(pid: u32, count: u8, samples: usize) -> Result<Self> {
        match Self::open_excluding_pid_with_channels(pid, count, samples) {
            Ok(capture) => Ok(capture),
            Err(primary_err) if count > 2 => {
                eprintln!(
                    "Audio: {count}-channel process-excluded loopback unsupported ({primary_err:#}); falling back to 2-channel loopback with surround upmix"
                );
                Self::open_excluding_pid_with_channels(pid, 2, samples)
            }
            Err(err) => Err(err),
        }
    }

    fn open_excluding_pid_with_channels(pid: u32, count: u8, samples: usize) -> Result<Self> {
        let event = unsafe { Owned::new(CreateEventW(None, false, false, None)?) };
        let client = crate::audio_exclude::activate_excluding_pid(pid)?;
        let channels = usize::from(count);
        let mask = match channels {
            2 => 3,
            6 => 0x3f,
            8 => 0x63f,
            _ => bail!("unsupported WASAPI speaker count"),
        };
        let format = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: 0xfffe,
                nChannels: count.into(),
                nSamplesPerSec: 48000,
                nAvgBytesPerSec: 48000 * 4 * u32::from(count),
                nBlockAlign: 4 * u16::from(count),
                wBitsPerSample: 32,
                cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 {
                wValidBitsPerSample: 32,
            },
            dwChannelMask: mask,
            SubFormat: IEEE_FLOAT,
        };
        let init_res = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                0,
                0,
                &format.Format,
                None,
            )
        };
        if init_res.is_err() {
            unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    0,
                    0,
                    &format.Format,
                    None,
                )
            }
            .context("WASAPI process-excluded loopback")?;
        }
        unsafe { client.SetEventHandle(*event) }.context("WASAPI capture event")?;
        let input: IAudioCaptureClient = unsafe { client.GetService() }?;
        let capacity =
            wasapi::buffer_capacity(unsafe { client.GetBufferSize()? } as usize, samples, channels);
        let pcm = vec![0.; capacity];
        unsafe {
            client.Start()?;
        }
        eprintln!(
            "Audio: WASAPI process-excluded loopback (excluding PID tree {pid}) {}",
            format_description(format)
        );
        Ok(Self {
            id: Vec::new(),
            excluded_pid: Some(pid),
            capture_channels: count,
            client,
            input,
            _keepalive: None,
            pcm,
            scratch: vec![0.; samples * channels],
            used: 0,
            read_state: wasapi::ReadState::default(),
            health_total: HealthCounters::default(),
            health_interval: HealthCounters::default(),
            last_health_log: Instant::now(),
            event,
        })
    }
    fn maybe_log_health(&mut self, now: Instant) {
        if now.saturating_duration_since(self.last_health_log) >= HEALTH_LOG_INTERVAL {
            self.last_health_log = now;
            if self.health_interval.any_nonzero() {
                eprintln!(
                    "Audio: WASAPI capture health (last 10s): discontinuities={}, overflows={}, zero_fill_injections={}, stale_partial_fades={}, timeout_skips={}",
                    self.health_interval.discontinuities,
                    self.health_interval.overflows,
                    self.health_interval.zero_fill_injections,
                    self.health_interval.stale_partial_fades,
                    self.health_interval.timeout_skips,
                );
                self.health_interval = HealthCounters::default();
            }
        }
    }
    fn read(&mut self, output_channels: u8, frame: &mut [f32], continuous: bool) -> i32 {
        let code = if self.capture_channels == output_channels {
            wasapi::read_frame(
                &self.input,
                self.event.0,
                self.capture_channels.into(),
                &mut self.pcm,
                &mut self.used,
                &mut self.read_state,
                frame,
                continuous,
                |event| {
                    self.health_total.record(event);
                    self.health_interval.record(event);
                },
            )
        } else {
            let frames = frame.len() / usize::from(output_channels);
            let needed = frames * usize::from(self.capture_channels);
            if self.scratch.len() != needed {
                self.scratch.resize(needed, 0.);
            }
            let code = wasapi::read_frame(
                &self.input,
                self.event.0,
                self.capture_channels.into(),
                &mut self.pcm,
                &mut self.used,
                &mut self.read_state,
                &mut self.scratch,
                continuous,
                |event| {
                    self.health_total.record(event);
                    self.health_interval.record(event);
                },
            );
            if code == wasapi::OK {
                upmix_stereo_to_surround(&self.scratch, usize::from(output_channels), frame);
            }
            code
        };
        self.maybe_log_health(Instant::now());
        code
    }
    fn read_event_driven(
        &mut self,
        output_channels: u8,
        frame: &mut [f32],
        timeout_ms: u32,
        continuous: bool,
    ) -> i32 {
        let code = if self.capture_channels == output_channels {
            wasapi::read_event_driven(
                &self.input,
                self.event.0,
                self.capture_channels.into(),
                &mut self.pcm,
                &mut self.used,
                frame,
                timeout_ms,
                continuous,
                |event| {
                    self.health_total.record(event);
                    self.health_interval.record(event);
                },
            )
        } else {
            let frames = frame.len() / usize::from(output_channels);
            let needed = frames * usize::from(self.capture_channels);
            if self.scratch.len() != needed {
                self.scratch.resize(needed, 0.);
            }
            let code = wasapi::read_event_driven(
                &self.input,
                self.event.0,
                self.capture_channels.into(),
                &mut self.pcm,
                &mut self.used,
                &mut self.scratch,
                timeout_ms,
                continuous,
                |event| {
                    self.health_total.record(event);
                    self.health_interval.record(event);
                },
            );
            if code == wasapi::OK {
                upmix_stereo_to_surround(&self.scratch, usize::from(output_channels), frame);
            }
            code
        };
        self.maybe_log_health(Instant::now());
        code
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
        if self.health_total.any_nonzero() {
            eprintln!(
                "Audio: WASAPI capture totals: discontinuities={}, overflows={}, zero_fill_injections={}, stale_partial_fades={}, timeout_skips={}",
                self.health_total.discontinuities,
                self.health_total.overflows,
                self.health_total.zero_fill_injections,
                self.health_total.stale_partial_fades,
                self.health_total.timeout_skips,
            );
        }
    }
}

struct RouteRestorerState {
    requested: bool,
    in_flight: bool,
    result: Option<Result<bool>>,
    closed: bool,
}

/// Runs `restore_stream_output()` off the 5 ms `Pro Audio` thread so COM,
/// route mutexes, and journal `fsync` never stall real-time audio pacing.
struct RouteRestorer {
    shared: Arc<(Mutex<RouteRestorerState>, Condvar)>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl RouteRestorer {
    fn start(mut restore_fn: impl FnMut() -> Result<bool> + Send + 'static) -> Option<Self> {
        let shared = Arc::new((
            Mutex::new(RouteRestorerState {
                requested: false,
                in_flight: false,
                result: None,
                closed: false,
            }),
            Condvar::new(),
        ));
        let worker_shared = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("piulink-audio-route".into())
            .spawn(move || {
                let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
                'worker: loop {
                    {
                        let (lock, cvar) = &*worker_shared;
                        let mut guard = match lock.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        while !guard.closed && !guard.requested {
                            guard = match cvar.wait(guard) {
                                Ok(g) => g,
                                Err(_) => break 'worker,
                            };
                        }
                        if guard.closed {
                            break;
                        }
                        guard.requested = false;
                        guard.in_flight = true;
                    }
                    let outcome = restore_fn();
                    let (lock, _) = &*worker_shared;
                    if let Ok(mut guard) = lock.lock() {
                        guard.in_flight = false;
                        if !guard.closed {
                            guard.result = Some(outcome);
                        }
                    }
                }
                drop(restore_fn);
                if com_ok {
                    unsafe { CoUninitialize() };
                }
            })
            .ok()?;
        Some(Self {
            shared,
            handle: Some(handle),
        })
    }

    fn request(&self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            if !guard.closed && !guard.in_flight && !guard.requested && guard.result.is_none() {
                guard.requested = true;
                cvar.notify_one();
            }
        }
    }

    fn poll_result(&self) -> Option<Result<bool>> {
        let (lock, _) = &*self.shared;
        lock.lock().ok()?.result.take()
    }

    fn is_busy(&self) -> bool {
        let (lock, _) = &*self.shared;
        lock.lock()
            .map(|guard| guard.requested || guard.in_flight)
            .unwrap_or(false)
    }
}

impl Drop for RouteRestorer {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.shared;
        if let Ok(mut guard) = lock.lock() {
            guard.closed = true;
            guard.requested = false;
            cvar.notify_all();
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub struct Loopback {
    capture: Option<Capture>,
    monitor: Option<Monitor>,
    retry_at: Instant,
    exclude_poller: ExcludePoller,
    exclude_muted: bool,
    channels: u8,
    samples: usize,
    continuous: bool,
    preferred_sink: Option<String>,
    unavailable: bool,
    route_pending: bool,
    route_restorer: Option<RouteRestorer>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_buffer_holds_eight_of_the_larger_device_or_packet_period() {
        for channels in [2, 6, 8] {
            assert_eq!(wasapi::buffer_capacity(960, 240, channels), 7680 * channels);
            assert_eq!(wasapi::buffer_capacity(240, 960, channels), 7680 * channels);
            assert_eq!(wasapi::buffer_capacity(480, 480, channels), 3840 * channels);
        }
    }

    #[test]
    fn describes_wasapi_format_with_valid_depth_and_speaker_positions() {
        for (subtype, channels, mask, expected) in [
            (IEEE_FLOAT, 2, 0x003, "F24 48000 2.0"),
            (PCM, 6, 0x03f, "S24 48000 5.1"),
            (PCM, 6, 0x60f, "S24 48000 5.1 (sidespeakers)"),
            (IEEE_FLOAT, 8, 0x63f, "F24 48000 7.1"),
            (
                GUID::zeroed(),
                4,
                0,
                "UNKNOWN24 48000 4 channels (unrecognized)",
            ),
        ] {
            let format = WAVEFORMATEXTENSIBLE {
                Format: WAVEFORMATEX {
                    nChannels: channels,
                    nSamplesPerSec: 48000,
                    wBitsPerSample: 32,
                    ..Default::default()
                },
                Samples: WAVEFORMATEXTENSIBLE_0 {
                    wValidBitsPerSample: 24,
                },
                dwChannelMask: mask,
                SubFormat: subtype,
            };
            assert_eq!(format_description(format), expected);
        }
    }

    #[test]
    fn only_default_render_console_notifications_mark_changed_when_no_preferred_sink() {
        let changed = Arc::new(AtomicBool::new(false));
        let preferred_sink_active = Arc::new(AtomicBool::new(false));
        let callback: IMMNotificationClient = Notifications {
            changed: changed.clone(),
            preferred_sink_active: preferred_sink_active.clone(),
        }
        .into();
        unsafe {
            callback
                .OnDefaultDeviceChanged(eCapture, eConsole, PCWSTR::null())
                .unwrap();
            callback
                .OnDefaultDeviceChanged(eRender, eCommunications, PCWSTR::null())
                .unwrap();
            callback
                .OnDefaultDeviceChanged(eRender, eMultimedia, PCWSTR::null())
                .unwrap();
            callback.OnDeviceAdded(PCWSTR::null()).unwrap();
            callback.OnDeviceRemoved(PCWSTR::null()).unwrap();
            callback
                .OnDeviceStateChanged(PCWSTR::null(), DEVICE_STATE_ACTIVE)
                .unwrap();
            callback
                .OnPropertyValueChanged(PCWSTR::null(), PROPERTYKEY::default())
                .unwrap();
            assert!(!changed.load(Ordering::Acquire));

            // Suppress default changes while a preferred sink is active.
            preferred_sink_active.store(true, Ordering::Release);
            callback
                .OnDefaultDeviceChanged(eRender, eConsole, PCWSTR::null())
                .unwrap();
            assert!(!changed.load(Ordering::Acquire));

            // Allow eRender + eConsole when no preferred sink is active.
            preferred_sink_active.store(false, Ordering::Release);
            callback
                .OnDefaultDeviceChanged(eRender, eConsole, PCWSTR::null())
                .unwrap();
        }
        assert!(changed.swap(false, Ordering::AcqRel));
        assert!(!changed.swap(false, Ordering::AcqRel));
    }

    #[test]
    fn health_counters_track_all_five_diagnostic_events() {
        let mut h = HealthCounters::default();
        assert!(!h.any_nonzero());
        h.record(wasapi::REPORT_DISCONTINUITY);
        h.record(wasapi::REPORT_OVERFLOW);
        h.record(wasapi::REPORT_ZERO_FILL);
        h.record(wasapi::REPORT_STALE_PARTIAL_FADE);
        h.record(wasapi::REPORT_TIMEOUT_SKIP);
        h.record(99);
        assert!(h.any_nonzero());
        assert_eq!(
            h,
            HealthCounters {
                discontinuities: 1,
                overflows: 1,
                zero_fill_injections: 1,
                stale_partial_fades: 1,
                timeout_skips: 1,
            }
        );
    }

    #[test]
    fn multi_tree_exclusion_mutes_without_retry_thrashing() {
        let mut capture = Loopback {
            capture: None,
            monitor: None,
            retry_at: Instant::now(),
            exclude_poller: ExcludePoller::start_with(Duration::from_millis(5), || {
                ExcludeState::Muted
            }),
            exclude_muted: false,
            channels: 2,
            samples: 240,
            continuous: true,
            preferred_sink: None,
            unavailable: false,
            route_pending: false,
            route_restorer: None,
        };
        let deadline = Instant::now() + Duration::from_secs(1);
        while capture.exclude_poller.current() != ExcludeState::Muted
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(2));
        }
        let mut frame = [1.0f32; 480];
        assert!(capture.read(&mut frame, || panic!("muted capture must not retry route")));
        assert!(capture.exclude_muted);
        assert!(!capture.unavailable);
        assert_eq!(frame, [0.0f32; 480]);
    }

    #[test]
    fn failed_output_restore_keeps_other_audio_out_of_the_stream() {
        let mut capture = Loopback::new(2, 240, true);
        let mut pcm = [1.; 480];
        assert!(capture.read(&mut pcm, || anyhow::bail!("test output unavailable")));
        assert!(capture.route_pending && capture.capture.is_none() && capture.monitor.is_none());
        assert_eq!(pcm, [0.; 480]);
    }

    #[test]
    fn background_route_restorer_does_not_block_loopback_read() {
        let started = Arc::new(AtomicBool::new(false));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_started = Arc::clone(&started);
        let worker_release = Arc::clone(&release);

        let mut capture = Loopback::new_with_route_restorer(2, 240, true, None, move || {
            worker_started.store(true, Ordering::Release);
            let (lock, cvar) = &*worker_release;
            let mut guard = lock.lock().unwrap();
            while !*guard {
                guard = cvar.wait(guard).unwrap();
            }
            anyhow::bail!("simulated async route failure")
        });

        let mut pcm = [1.0f32; 480];
        let t0 = Instant::now();
        assert!(capture.read(&mut pcm, || panic!("sync restore must not run")));
        assert!(
            t0.elapsed() < Duration::from_millis(50),
            "Loopback::read blocked for {:?}",
            t0.elapsed()
        );
        assert_eq!(pcm, [0.0f32; 480]);

        let wait_start = Instant::now();
        while !started.load(Ordering::Acquire) && wait_start.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(started.load(Ordering::Acquire));

        // Release the worker and wait for Loopback::read to observe the async error.
        {
            let (lock, cvar) = &*release;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        while !capture.route_pending && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            capture.read(&mut pcm, || panic!("sync restore must not run"));
        }
        assert!(capture.route_pending);
    }

    #[test]
    fn upmix_stereo_to_surround_maps_front_left_and_right_cleanly() {
        let stereo = [0.25f32, -0.5, 0.75, 0.125];
        let mut out51 = [9.0f32; 12];
        upmix_stereo_to_surround(&stereo, 6, &mut out51);
        assert_eq!(
            out51,
            [0.25, -0.5, 0.0, 0.0, 0.0, 0.0, 0.75, 0.125, 0.0, 0.0, 0.0, 0.0]
        );
        let mut out71 = [9.0f32; 16];
        upmix_stereo_to_surround(&stereo, 8, &mut out71);
        assert_eq!(
            out71,
            [
                0.25, -0.5, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.75, 0.125, 0.0, 0.0, 0.0, 0.0, 0.0,
                0.0
            ]
        );
    }

    #[test]
    fn fade_out_tail_ramps_last_samples_to_zero() {
        let mut pcm = [1.0f32; 8];
        wasapi::fade_out_tail(&mut pcm, 2);
        assert_eq!(pcm[6], 0.0);
        assert_eq!(pcm[7], 0.0);
        assert!(pcm[0] > pcm[2] && pcm[2] > pcm[4] && pcm[4] > pcm[6]);
    }

    #[test]
    fn unavailable_endpoint_supplies_silence_during_retry() {
        let mut capture = Loopback::new(2, 240, true);
        capture.invalidate();
        capture.retry_at = Instant::now() + Duration::from_secs(1);
        let mut frame = [1.; 480];
        assert!(capture.read(&mut frame, || panic!("retry ran before its deadline")));
        assert_eq!(frame, [0.; 480]);
        assert!(capture.monitor.is_none() && capture.capture.is_none());
    }

    #[test]
    #[ignore = "requires a Windows default rendering endpoint"]
    fn invalidated_capture_can_reopen_without_a_new_session() {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        }
        {
            let mut capture = Loopback::new(2, 240, true);
            let mut frame = [0.; 480];
            capture.read(&mut frame, || Ok(false));
            let original = capture.capture.as_ref().unwrap().id.clone();
            capture.invalidate();
            assert!(capture.capture.is_none());
            capture.retry_at = Instant::now();
            capture.read(&mut frame, || Ok(false));
            assert_eq!(capture.capture.as_ref().unwrap().id, original);
        }
        unsafe {
            CoUninitialize();
        }
    }

    #[test]
    #[ignore = "requires live Steam Streaming Speakers virtual audio device"]
    fn live_steam_streaming_speakers_continuity_and_wakeup() {
        use std::f32::consts::TAU;
        use std::sync::atomic::AtomicBool;

        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stop_render = Arc::clone(&stop);

        // Background render thread playing 2.0s 440Hz sine -> 0.5s silence -> 2.0s 440Hz sine
        // directly to Steam Streaming Speakers without changing Windows default device.
        let render_thread = std::thread::spawn(move || {
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            }
            let monitor = Monitor::new(Some("Steam Streaming Speakers".to_string()))
                .expect("monitor for Steam Streaming Speakers");
            let (endpoint, _id) = monitor.current().expect("Steam Streaming Speakers endpoint");
            let client: IAudioClient = unsafe { endpoint.Activate(CLSCTX_ALL, None) }
                .expect("activate render client");
            let mix = unsafe { client.GetMixFormat() }.expect("mix format");
            let rate = unsafe { (*mix).nSamplesPerSec } as f32;
            let channels = unsafe { (*mix).nChannels } as usize;
            let block_align = unsafe { (*mix).nBlockAlign } as usize;
            let is_float = unsafe {
                (*mix).wFormatTag == 0x0003
                    || ((*mix).wFormatTag == 0xfffe && (*mix).wBitsPerSample == 32)
            };
            unsafe {
                client
                    .Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, mix, None)
                    .expect("init render client");
                CoTaskMemFree(Some(mix as _));
            }
            let buf_frames = unsafe { client.GetBufferSize() }.expect("buffer size") as usize;
            let render: IAudioRenderClient =
                unsafe { client.GetService() }.expect("IAudioRenderClient");
            unsafe {
                client.Start().expect("start render");
            }

            let mut sample_idx: u64 = 0;
            let phase1_end = (rate * 2.0) as u64;
            let phase2_end = (rate * 2.5) as u64;
            let phase3_end = (rate * 5.0) as u64;

            while !stop_render.load(Ordering::Acquire) && sample_idx < phase3_end {
                let padding = unsafe { client.GetCurrentPadding() }.unwrap_or(0) as usize;
                let avail = buf_frames.saturating_sub(padding);
                if avail > 0 {
                    let to_write = avail.min((phase3_end - sample_idx) as usize);
                    if let Ok(ptr) = unsafe { render.GetBuffer(to_write as u32) } {
                        let silent_phase = sample_idx >= phase1_end && sample_idx < phase2_end;
                        if silent_phase {
                            unsafe {
                                std::ptr::write_bytes(ptr, 0, to_write * block_align);
                            }
                            sample_idx += to_write as u64;
                        } else if is_float && block_align == channels * 4 {
                            let slice = unsafe {
                                std::slice::from_raw_parts_mut(ptr as *mut f32, to_write * channels)
                            };
                            for f in 0..to_write {
                                let t = sample_idx as f32 / rate;
                                let v = if sample_idx >= phase1_end && sample_idx < phase2_end {
                                    0.0
                                } else {
                                    0.25 * (TAU * 440.0 * t).sin()
                                };
                                for c in 0..channels {
                                    slice[f * channels + c] = v;
                                }
                                sample_idx += 1;
                            }
                        } else {
                            unsafe {
                                std::ptr::write_bytes(ptr, 0, to_write * block_align);
                            }
                            sample_idx += to_write as u64;
                        }
                        let _ = unsafe { render.ReleaseBuffer(to_write as u32, 0) };
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = unsafe { client.Stop() };
            unsafe {
                CoUninitialize();
            }
        });

        let timer = crate::windows_timer::Timer::open().expect("high-res timer");
        let mut capture =
            Loopback::new_with_sink(2, 240, true, Some("Steam Streaming Speakers".to_string()));
        let mut frame = [0.0f32; 480];
        let mut captured_left: Vec<f32> = Vec::with_capacity(900 * 240);
        let mut frame_rms: Vec<f32> = Vec::with_capacity(900);

        let start = Instant::now();
        let step = Duration::from_millis(5);
        for tick in 0..900u32 {
            let deadline = start + step * tick;
            let _ = timer.wait_until(deadline);
            let ok = capture.read(&mut frame, || Ok(false));
            assert!(ok, "continuous loopback read must return true");
            let mut sum_sq = 0.0f32;
            for i in 0..240 {
                let l = frame[i * 2];
                captured_left.push(l);
                sum_sq += l * l;
            }
            frame_rms.push((sum_sq / 240.0).sqrt());
        }

        stop.store(true, Ordering::Release);
        let _ = render_thread.join();

        let cap = capture.capture.as_ref().expect("active capture");
        let keepalive_active = cap._keepalive.is_some();
        let health = cap.health_total;

        // Analyze steady active interiors: Phase 1 (ticks 80..360 = 0.4s..1.8s) and Phase 3 (ticks 580..860 = 2.9s..4.3s)
        let mut phase1_dropouts = 0usize;
        let mut phase3_dropouts = 0usize;
        for &r in &frame_rms[80..360] {
            if r < 0.05 {
                phase1_dropouts += 1;
            }
        }
        for &r in &frame_rms[580..860] {
            if r < 0.05 {
                phase3_dropouts += 1;
            }
        }

        // Check sample-to-sample continuity in steady sine regions (440Hz @ 48kHz amp 0.25 -> max delta ~0.0144)
        let mut phase1_glitches = 0usize;
        for w in captured_left[80 * 240..360 * 240].windows(2) {
            if (w[1] - w[0]).abs() > 0.06 {
                phase1_glitches += 1;
            }
        }
        let mut phase3_glitches = 0usize;
        for w in captured_left[580 * 240..860 * 240].windows(2) {
            if (w[1] - w[0]).abs() > 0.06 {
                phase3_glitches += 1;
            }
        }

        eprintln!(
            "LIVE STEAM SPEAKER RESULT: keepalive={keepalive_active}, health={health:?}, \
             phase1_dropouts={phase1_dropouts}/280, phase1_glitches={phase1_glitches}, \
             phase3_dropouts={phase3_dropouts}/280, phase3_glitches={phase3_glitches}"
        );

        assert!(keepalive_active, "SilentRenderKeepalive must be active on Steam Streaming Speakers");
        assert_eq!(health.overflows, 0, "expected 0 overflows");
        assert_eq!(health.zero_fill_injections, 0, "expected 0 zero-fill silence injections");
        assert_eq!(phase1_dropouts, 0, "expected 0 silent dropouts in phase 1");
        assert_eq!(phase3_dropouts, 0, "expected 0 silent dropouts in phase 3 after 500ms pause");
        assert_eq!(phase1_glitches, 0, "expected 0 waveform glitches in phase 1");
        assert_eq!(phase3_glitches, 0, "expected 0 waveform glitches in phase 3");

        drop(capture);
        unsafe {
            CoUninitialize();
        }
    }
}
impl Loopback {
    pub fn new(channels: u8, samples: usize, continuous: bool) -> Self {
        Self::new_with_sink(channels, samples, continuous, None)
    }

    pub fn new_with_sink(
        channels: u8,
        samples: usize,
        continuous: bool,
        preferred_sink: Option<String>,
    ) -> Self {
        Self {
            capture: None,
            monitor: None,
            retry_at: Instant::now(),
            exclude_poller: ExcludePoller::start(EXCLUDE_POLL_INTERVAL),
            exclude_muted: false,
            channels,
            samples,
            continuous,
            preferred_sink,
            unavailable: false,
            route_pending: false,
            route_restorer: None,
        }
    }

    pub fn new_with_route_restorer(
        channels: u8,
        samples: usize,
        continuous: bool,
        preferred_sink: Option<String>,
        restore_fn: impl FnMut() -> Result<bool> + Send + 'static,
    ) -> Self {
        Self {
            capture: None,
            monitor: None,
            retry_at: Instant::now(),
            exclude_poller: ExcludePoller::start(EXCLUDE_POLL_INTERVAL),
            exclude_muted: false,
            channels,
            samples,
            continuous,
            preferred_sink,
            unavailable: false,
            route_pending: false,
            route_restorer: RouteRestorer::start(restore_fn),
        }
    }
    fn refresh_for(&mut self, desired: ExcludeState) -> Result<()> {
        match desired {
            ExcludeState::Muted => {
                self.enter_exclude_muted();
                return Ok(());
            }
            ExcludeState::Pid(pid) => {
                if self.capture.as_ref().is_none_or(|c| c.excluded_pid != Some(pid)) {
                    self.capture = None;
                    self.capture =
                        Some(Capture::open_excluding_pid(pid, self.channels, self.samples)?);
                }
                self.unavailable = false;
                return Ok(());
            }
            ExcludeState::None => {}
        }
        if self.monitor.is_none() {
            self.monitor = Some(Monitor::new(self.preferred_sink.clone())?);
        }
        let Some(monitor) = self.monitor.as_ref() else {
            bail!("audio endpoint monitor unavailable");
        };
        let (endpoint, id) = monitor.current()?;
        if self
            .capture
            .as_ref()
            .is_some_and(|c| c.excluded_pid.is_none() && c.id == id)
        {
            return Ok(());
        }
        let capture = Capture::open(endpoint, id, self.channels, self.samples)?;
        self.capture = Some(capture);
        self.unavailable = false;
        eprintln!("Audio: attached default Windows render endpoint");
        Ok(())
    }
    fn enter_exclude_muted(&mut self) {
        if !self.exclude_muted {
            self.exclude_muted = true;
            self.capture = None;
            self.monitor = None;
            eprintln!(
                "Audio: multiple separate excluded process trees detected; muting loopback capture until resolved"
            );
        }
    }
    fn apply_restore_result(&mut self, outcome: Result<bool>, desired_exclude: ExcludeState) {
        match outcome {
            Ok(changed_format) => {
                if changed_format {
                    self.capture = None;
                }
                self.route_pending = false;
            }
            Err(error) => {
                let first_failure = !self.route_pending;
                if first_failure {
                    self.capture = None;
                    eprintln!(
                        "Audio: virtual stream output could not be selected, retrying at fixed interval: {error:#}"
                    );
                }
                self.route_pending = true;
                self.retry_at = Instant::now() + RETRY_DELAY.saturating_mul(2);
            }
        }
        if !self.route_pending && self.refresh_for(desired_exclude).is_err() {
            self.invalidate();
        }
    }
    fn invalidate(&mut self) {
        self.capture = None;
        self.monitor = None;
        self.retry_at = Instant::now() + RETRY_DELAY;
        if !self.unavailable {
            eprintln!("Audio: render endpoint unavailable, retrying capture");
            self.unavailable = true;
        }
    }
    pub fn read(&mut self, frame: &mut [f32], restore_output: impl FnOnce() -> Result<bool>) -> bool {
        self.read_inner(frame, None, restore_output)
    }

    pub fn read_event_driven(
        &mut self,
        frame: &mut [f32],
        timeout_ms: u32,
        restore_output: impl FnOnce() -> Result<bool>,
    ) -> bool {
        self.read_inner(frame, Some(timeout_ms), restore_output)
    }

    fn read_inner(
        &mut self,
        frame: &mut [f32],
        event_timeout_ms: Option<u32>,
        restore_output: impl FnOnce() -> Result<bool>,
    ) -> bool {
        let desired_exclude = self.exclude_poller.current();
        if desired_exclude == ExcludeState::Muted {
            self.enter_exclude_muted();
            if let Some(ms) = event_timeout_ms {
                let sleep_ms = if self.continuous {
                    (self.samples / 48).clamp(1, 60) as u64
                } else {
                    u64::from(ms.min(20))
                };
                std::thread::sleep(Duration::from_millis(sleep_ms));
            }
            if self.continuous {
                frame.fill(0.);
            }
            return self.continuous;
        }
        if self.exclude_muted {
            self.exclude_muted = false;
            self.retry_at = Instant::now();
            eprintln!("Audio: excluded process state resolved; resuming loopback capture");
        }
        let changed = self
            .monitor
            .as_ref()
            .is_some_and(|m| m.changed.load(Ordering::Acquire));
        if let Some(capture) = self.capture.as_ref() {
            let desired_pid = match desired_exclude {
                ExcludeState::Pid(pid) => Some(pid),
                ExcludeState::None | ExcludeState::Muted => None,
            };
            if !self.route_pending && capture.excluded_pid != desired_pid {
                if self.refresh_for(desired_exclude).is_err() {
                    self.invalidate();
                }
            }
        }
        if self.route_restorer.is_some() {
            let outcome = self
                .route_restorer
                .as_ref()
                .and_then(RouteRestorer::poll_result);
            if let Some(outcome) = outcome {
                self.apply_restore_result(outcome, desired_exclude);
            }
            if (changed && !self.route_pending)
                || ((self.capture.is_none() || self.route_pending)
                    && Instant::now() >= self.retry_at)
            {
                if let Some(restorer) = self.route_restorer.as_ref() {
                    if !restorer.is_busy() {
                        if let Some(m) = self.monitor.as_ref() {
                            let _ = m.changed.swap(false, Ordering::AcqRel);
                        }
                        restorer.request();
                    }
                }
            }
        } else if (changed && !self.route_pending)
            || ((self.capture.is_none() || self.route_pending) && Instant::now() >= self.retry_at)
        {
            if let Some(m) = self.monitor.as_ref() {
                let _ = m.changed.swap(false, Ordering::AcqRel);
            }
            let outcome = restore_output();
            self.apply_restore_result(outcome, desired_exclude);
        }
        if let Some(capture) = self.capture.as_mut() {
            let code = match event_timeout_ms {
                Some(ms) => capture.read_event_driven(self.channels, frame, ms, self.continuous),
                None => capture.read(self.channels, frame, self.continuous),
            };
            match code {
                wasapi::OK => return true,
                wasapi::TIMEOUT => {
                    if self.continuous {
                        frame.fill(0.);
                    }
                    return self.continuous;
                }
                _ => {
                    // Attempt one immediate re-open on transient invalidation
                    // before falling back to the 250ms retry backoff.
                    self.capture = None;
                    if !self.route_pending && self.refresh_for(desired_exclude).is_ok() {
                        if let Some(reopened) = self.capture.as_mut() {
                            let code = match event_timeout_ms {
                                Some(ms) => reopened.read_event_driven(
                                    self.channels,
                                    frame,
                                    ms,
                                    self.continuous,
                                ),
                                None => reopened.read(self.channels, frame, self.continuous),
                            };
                            match code {
                                wasapi::OK => return true,
                                wasapi::TIMEOUT => {
                                    if self.continuous {
                                        frame.fill(0.);
                                    }
                                    return self.continuous;
                                }
                                _ => self.invalidate(),
                            }
                        }
                    } else {
                        self.invalidate();
                    }
                }
            }
        }
        if let Some(ms) = event_timeout_ms {
            let sleep_ms = if self.continuous {
                (self.samples / 48).clamp(1, 60) as u64
            } else {
                u64::from(ms.min(20))
            };
            std::thread::sleep(Duration::from_millis(sleep_ms));
        }
        if self.continuous {
            frame.fill(0.);
        }
        self.continuous
    }
}
