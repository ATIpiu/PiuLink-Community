use crate::wasapi;
use anyhow::{bail, Context, Result};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};
use windows::core::{implement, Owned, GUID, PCWSTR};
use windows::Win32::{
    Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
    Foundation::{HANDLE, PROPERTYKEY},
    Media::Audio::*,
    System::{Com::StructuredStorage::PropVariantToStringAlloc, Com::*, Threading::CreateEventW},
};

const IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const RETRY_DELAY: Duration = Duration::from_millis(250);
const EXCLUDE_POLL_INTERVAL: Duration = Duration::from_secs(2);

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
struct Notifications(Arc<AtomicBool>);

#[allow(non_snake_case)]
impl IMMNotificationClient_Impl for Notifications_Impl {
    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        _: ERole,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender {
            self.0.store(true, Ordering::Release);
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
    preferred_sink: Option<String>,
}
impl Monitor {
    fn new(preferred_sink: Option<String>) -> Result<Self> {
        let devices: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let changed = Arc::new(AtomicBool::new(false));
        let callback: IMMNotificationClient = Notifications(changed.clone()).into();
        unsafe {
            devices.RegisterEndpointNotificationCallback(&callback)?;
        }
        Ok(Self {
            devices,
            callback,
            changed,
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
            self.find_by_name_or_id(target)?
                .unwrap_or(unsafe { self.devices.GetDefaultAudioEndpoint(eRender, eConsole)? })
        } else {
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
                if let Ok(prop) = unsafe { store.GetValue(&PKEY_Device_FriendlyName) } {
                    if let Ok(pw) = unsafe { PropVariantToStringAlloc(&prop) } {
                        let friendly = unsafe { pw.to_string().unwrap_or_default() };
                        unsafe {
                            CoTaskMemFree(Some(pw.as_ptr().cast()));
                        }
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

struct Capture {
    id: Vec<u16>,
    excluded_pid: Option<u32>,
    capture_channels: u8,
    client: IAudioClient,
    input: IAudioCaptureClient,
    pcm: Vec<f32>,
    scratch: Vec<f32>,
    used: usize,
    stale_partial: u8,
    discontinuities: u64,
    overflows: u64,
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
        unsafe {
            client.Start()?;
        }
        eprintln!(
            "Audio: WASAPI event-driven loopback {}",
            format_description(format)
        );
        Ok(Self {
            id,
            excluded_pid: None,
            capture_channels: count,
            client,
            input,
            pcm,
            scratch: vec![0.; samples * channels],
            used: 0,
            stale_partial: 0,
            discontinuities: 0,
            overflows: 0,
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
            pcm,
            scratch: vec![0.; samples * channels],
            used: 0,
            stale_partial: 0,
            discontinuities: 0,
            overflows: 0,
            event,
        })
    }
    fn read(&mut self, output_channels: u8, frame: &mut [f32], continuous: bool) -> i32 {
        if self.capture_channels == output_channels {
            return wasapi::read_frame(
                &self.input,
                self.event.0,
                self.capture_channels.into(),
                &mut self.pcm,
                &mut self.used,
                &mut self.stale_partial,
                frame,
                continuous,
                |event| match event {
                    1 => self.discontinuities += 1,
                    2 => self.overflows += 1,
                    _ => (),
                },
            );
        }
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
            &mut self.stale_partial,
            &mut self.scratch,
            continuous,
            |event| match event {
                1 => self.discontinuities += 1,
                2 => self.overflows += 1,
                _ => (),
            },
        );
        if code == wasapi::OK {
            upmix_stereo_to_surround(&self.scratch, usize::from(output_channels), frame);
        }
        code
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
        if self.discontinuities != 0 || self.overflows != 0 {
            eprintln!(
                "Audio: WASAPI capture reported {} discontinuities and {} buffer overflows",
                self.discontinuities, self.overflows
            );
        }
    }
}

pub struct Loopback {
    capture: Option<Capture>,
    monitor: Option<Monitor>,
    retry_at: Instant,
    exclude_check_at: Instant,
    channels: u8,
    samples: usize,
    continuous: bool,
    preferred_sink: Option<String>,
    unavailable: bool,
    route_pending: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_buffer_holds_two_of_the_larger_device_or_packet_period() {
        for channels in [2, 6, 8] {
            assert_eq!(wasapi::buffer_capacity(960, 240, channels), 1920 * channels);
            assert_eq!(wasapi::buffer_capacity(240, 960, channels), 1920 * channels);
            assert_eq!(wasapi::buffer_capacity(480, 480, channels), 960 * channels);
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
    fn only_default_render_notifications_mark_the_endpoint_changed() {
        let changed = Arc::new(AtomicBool::new(false));
        let callback: IMMNotificationClient = Notifications(changed.clone()).into();
        unsafe {
            callback
                .OnDefaultDeviceChanged(eCapture, eConsole, PCWSTR::null())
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
            callback
                .OnDefaultDeviceChanged(eRender, eConsole, PCWSTR::null())
                .unwrap();
            callback
                .OnDefaultDeviceChanged(eRender, eCommunications, PCWSTR::null())
                .unwrap();
        }
        assert!(changed.swap(false, Ordering::AcqRel));
        assert!(!changed.swap(false, Ordering::AcqRel));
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
            exclude_check_at: Instant::now(),
            channels,
            samples,
            continuous,
            preferred_sink,
            unavailable: false,
            route_pending: false,
        }
    }
    fn refresh(&mut self) -> Result<()> {
        let targets = crate::audio_exclude::configured_excluded_processes();
        let target = crate::audio_exclude::resolve_excluded_pid(&targets)?;
        self.refresh_for(target)
    }

    fn refresh_for(&mut self, target_pid: Option<u32>) -> Result<()> {
        self.exclude_check_at = Instant::now() + EXCLUDE_POLL_INTERVAL;
        if let Some(pid) = target_pid {
            if self.capture.as_ref().is_none_or(|c| c.excluded_pid != Some(pid)) {
                self.capture = None;
                self.capture = Some(Capture::open_excluding_pid(pid, self.channels, self.samples)?);
            }
            self.unavailable = false;
            return Ok(());
        }
        if self.monitor.is_none() {
            self.monitor = Some(Monitor::new(self.preferred_sink.clone())?);
        }
        let (endpoint, id) = self.monitor.as_ref().unwrap().current()?;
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
        let changed = self
            .monitor
            .as_ref()
            .is_some_and(|m| m.changed.swap(false, Ordering::AcqRel));
        let exclude_due = self.capture.is_some() && Instant::now() >= self.exclude_check_at;
        if exclude_due && !self.route_pending {
            let targets = crate::audio_exclude::configured_excluded_processes();
            let current_pid = self.capture.as_ref().and_then(|c| c.excluded_pid);
            self.exclude_check_at = Instant::now() + EXCLUDE_POLL_INTERVAL;
            let result = crate::audio_exclude::resolve_excluded_pid(&targets).and_then(|desired| {
                if desired == current_pid { Ok(()) } else { self.refresh_for(desired) }
            });
            if result.is_err() {
                self.invalidate();
            }
        }
        if (changed && !self.route_pending)
            || ((self.capture.is_none() || self.route_pending) && Instant::now() >= self.retry_at)
        {
            match restore_output() {
                Ok(changed_format) => {
                    if changed_format {
                        self.capture = None;
                    }
                    self.route_pending = false;
                }
                Err(error) => {
                    if !self.route_pending {
                        self.capture = None;
                        eprintln!("Audio: virtual stream output could not be selected, retrying: {error:#}");
                    }
                    self.route_pending = true;
                    self.retry_at = Instant::now() + RETRY_DELAY;
                }
            }
            if !self.route_pending && self.refresh().is_err() {
                self.invalidate();
            }
        }
        if let Some(capture) = self.capture.as_mut() {
            match capture.read(self.channels, frame, self.continuous) {
                wasapi::OK => return true,
                wasapi::TIMEOUT => return false,
                _ => self.invalidate(),
            }
        }
        if self.continuous {
            frame.fill(0.);
        }
        self.continuous
    }
}
