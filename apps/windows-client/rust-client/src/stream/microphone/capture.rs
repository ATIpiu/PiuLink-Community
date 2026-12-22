use super::{Failure, SAMPLE_RATE};
use std::{
    ptr, slice,
    sync::atomic::{AtomicBool, Ordering},
};
use windows::{
    core::{Interface, HSTRING},
    Win32::{
        Media::Audio::{
            eCapture, eCommunications, eConsole, eMultimedia, AudioCategory_Communications,
            AudioClientProperties, Endpoints::IAudioEndpointVolume, IAudioCaptureClient,
            IAudioClient, IAudioClient2, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
            AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
        },
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
        },
    },
};

const MAX_PACKETS_PER_POLL: usize = 32;
const SAMPLE_BYTES: usize = size_of::<i16>();

pub(super) struct Apartment;

impl Apartment {
    pub(super) fn enter() -> Result<Self, Failure> {
        unsafe { local(CoInitializeEx(None, COINIT_MULTITHREADED).ok())? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub(super) struct Source {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    capacity: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndpointCandidate<'a> {
    Device(&'a str),
    Communications,
    Console,
    Multimedia,
}

#[derive(Debug)]
enum OpenError {
    Muted,
    Windows(#[allow(dead_code)] windows::core::Error),
}

impl From<windows::core::Error> for OpenError {
    fn from(err: windows::core::Error) -> Self {
        Self::Windows(err)
    }
}

impl Source {
    pub(super) fn open() -> Result<Self, Failure> {
        Self::open_device(None)
    }

    pub(super) fn open_device(selected_device: Option<&str>) -> Result<Self, Failure> {
        let format = WAVEFORMATEX {
            wFormatTag: 1,
            nChannels: 1,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * SAMPLE_BYTES as u32,
            nBlockAlign: SAMPLE_BYTES as u16,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        unsafe {
            let endpoints: IMMDeviceEnumerator =
                local(CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL))?;
            open_with_candidates(
                selected_device,
                |candidate| open_candidate(&endpoints, candidate, &format),
                |_| true,
                |_| Failure::LocalCapture,
                |_| Failure::SelectedLocalCapture,
            )
        }
    }

    pub(super) fn read(
        &self,
        cancel: &AtomicBool,
        mut consume: impl FnMut(&[u8], usize, bool) -> Result<(), Failure>,
    ) -> Result<bool, Failure> {
        let mut read = false;
        for _ in 0..MAX_PACKETS_PER_POLL {
            if cancel.load(Ordering::Acquire)
                || unsafe { local(self.capture.GetNextPacketSize())? } == 0
            {
                break;
            }
            let mut bytes = ptr::null_mut();
            let mut sample_count = 0;
            let mut flags = 0;
            // The WASAPI pointer stays valid until ReleaseBuffer on this apartment.
            unsafe {
                local(self.capture.GetBuffer(
                    &mut bytes,
                    &mut sample_count,
                    &mut flags,
                    None,
                    None,
                ))?;
                if sample_count == 0 {
                    local(self.capture.ReleaseBuffer(0))?;
                    break;
                }
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let discontinuity = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
                let length = sample_count as usize * SAMPLE_BYTES;
                let consumed = if sample_count > self.capacity {
                    Err(Failure::LocalCapture)
                } else if silent {
                    consume(&[], length, discontinuity)
                } else if bytes.is_null() {
                    Err(Failure::LocalCapture)
                } else {
                    consume(slice::from_raw_parts(bytes, length), 0, discontinuity)
                };
                let released = local(self.capture.ReleaseBuffer(sample_count));
                consumed.and(released)?;
            }
            read = true;
        }
        Ok(read)
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

fn open_with_candidates<T, E>(
    selected_device: Option<&str>,
    mut try_open: impl FnMut(EndpointCandidate<'_>) -> Result<T, E>,
    should_fallback: impl Fn(&E) -> bool,
    map_default_err: impl FnOnce(E) -> Failure,
    map_selected_err: impl FnOnce(E) -> Failure,
) -> Result<T, Failure> {
    if let Some(device_id) = selected_device.map(str::trim).filter(|id| !id.is_empty()) {
        // Never silently switch to another physical mic when the user picked a specific one.
        return try_open(EndpointCandidate::Device(device_id)).map_err(map_selected_err);
    }

    let candidates = [
        EndpointCandidate::Communications,
        EndpointCandidate::Console,
        EndpointCandidate::Multimedia,
    ];
    let mut primary_err = None;
    for candidate in candidates {
        match try_open(candidate) {
            Ok(source) => return Ok(source),
            Err(err) => {
                let fallback = should_fallback(&err);
                if primary_err.is_none() {
                    primary_err = Some(err);
                }
                if !fallback {
                    break;
                }
            }
        }
    }
    Err(map_default_err(primary_err.expect("at least one default candidate")))
}

unsafe fn open_candidate(
    endpoints: &IMMDeviceEnumerator,
    candidate: EndpointCandidate<'_>,
    format: &WAVEFORMATEX,
) -> Result<Source, OpenError> {
    let endpoint = match candidate {
        EndpointCandidate::Device(device_id) => endpoints.GetDevice(&HSTRING::from(device_id))?,
        EndpointCandidate::Communications => {
            endpoints.GetDefaultAudioEndpoint(eCapture, eCommunications)?
        }
        EndpointCandidate::Console => endpoints.GetDefaultAudioEndpoint(eCapture, eConsole)?,
        EndpointCandidate::Multimedia => {
            endpoints.GetDefaultAudioEndpoint(eCapture, eMultimedia)?
        }
    };
    open_endpoint(&endpoint, format)
}

unsafe fn open_endpoint(
    endpoint: &IMMDevice,
    format: &WAVEFORMATEX,
) -> Result<Source, OpenError> {
    let volume = endpoint
        .Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
        .ok();
    require_unmuted(volume.as_ref())?;
    let client: IAudioClient = endpoint.Activate(CLSCTX_ALL, None)?;
    if let Ok(communications) = client.cast::<IAudioClient2>() {
        let properties = AudioClientProperties {
            cbSize: size_of::<AudioClientProperties>() as u32,
            eCategory: AudioCategory_Communications,
            ..Default::default()
        };
        let _ = communications.SetClientProperties(&properties);
    }
    client.Initialize(
        AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
        1_000_000,
        0,
        format,
        None,
    )?;
    let capacity = client.GetBufferSize()?;
    let capture = client.GetService()?;
    client.Start()?;
    Ok(Source {
        client,
        capture,
        capacity,
    })
}

fn require_unmuted(volume: Option<&IAudioEndpointVolume>) -> Result<(), OpenError> {
    if let Some(volume) = volume {
        if unsafe { volume.GetMute()? }.as_bool() {
            return Err(OpenError::Muted);
        }
    }
    Ok(())
}

fn local<T>(result: windows::core::Result<T>) -> Result<T, Failure> {
    result.map_err(|_| Failure::LocalCapture)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_selection_uses_communications_without_touching_console_when_it_succeeds() {
        let mut tried = Vec::new();
        let result = open_with_candidates(
            None,
            |candidate| {
                tried.push(format!("{candidate:?}"));
                match candidate {
                    EndpointCandidate::Communications => Ok("comm-client"),
                    _ => Err("unexpected"),
                }
            },
            |_| true,
            |_| Failure::LocalCapture,
            |_| Failure::SelectedLocalCapture,
        );
        assert_eq!(result, Ok("comm-client"));
        assert_eq!(tried, vec!["Communications"]);
    }

    #[test]
    fn default_selection_falls_back_to_console_when_communications_init_fails() {
        let mut tried = Vec::new();
        let result = open_with_candidates(
            None,
            |candidate| {
                tried.push(format!("{candidate:?}"));
                match candidate {
                    EndpointCandidate::Communications => Err("activate-or-init-failed"),
                    EndpointCandidate::Console => Ok("console-client"),
                    EndpointCandidate::Multimedia | EndpointCandidate::Device(_) => {
                        Err("unexpected")
                    }
                }
            },
            |_| true,
            |_| Failure::LocalCapture,
            |_| Failure::SelectedLocalCapture,
        );
        assert_eq!(result, Ok("console-client"));
        assert_eq!(tried, vec!["Communications", "Console"]);
    }

    #[test]
    fn default_selection_falls_back_when_communications_is_muted() {
        let mut tried = Vec::new();
        let result: Result<&str, Failure> = open_with_candidates(
            None,
            |candidate| {
                tried.push(format!("{candidate:?}"));
                match candidate {
                    EndpointCandidate::Communications => Err(OpenError::Muted),
                    EndpointCandidate::Console => Ok("console-client"),
                    EndpointCandidate::Multimedia | EndpointCandidate::Device(_) => {
                        Err(OpenError::Muted)
                    }
                }
            },
            |_| true,
            |_| Failure::LocalCapture,
            |_| Failure::SelectedLocalCapture,
        );
        assert_eq!(result, Ok("console-client"));
        assert_eq!(tried, vec!["Communications", "Console"]);
    }

    #[test]
    fn default_selection_falls_back_to_multimedia_when_communications_and_console_are_muted() {
        let mut tried = Vec::new();
        let result: Result<&str, Failure> = open_with_candidates(
            None,
            |candidate| {
                tried.push(format!("{candidate:?}"));
                match candidate {
                    EndpointCandidate::Communications | EndpointCandidate::Console => {
                        Err(OpenError::Muted)
                    }
                    EndpointCandidate::Multimedia => Ok("multimedia-client"),
                    EndpointCandidate::Device(_) => Err(OpenError::Muted),
                }
            },
            |_| true,
            |_| Failure::LocalCapture,
            |_| Failure::SelectedLocalCapture,
        );
        assert_eq!(result, Ok("multimedia-client"));
        assert_eq!(tried, vec!["Communications", "Console", "Multimedia"]);
    }

    #[test]
    fn default_selection_preserves_primary_error_when_all_default_roles_fail() {
        let mut tried = Vec::new();
        let mut captured_primary = None;
        let result: Result<&str, Failure> = open_with_candidates(
            None,
            |candidate| {
                tried.push(format!("{candidate:?}"));
                match candidate {
                    EndpointCandidate::Communications => Err("primary-comm-error"),
                    EndpointCandidate::Console => Err("secondary-console-error"),
                    EndpointCandidate::Multimedia => Err("tertiary-multimedia-error"),
                    EndpointCandidate::Device(_) => Err("unexpected"),
                }
            },
            |_| true,
            |err| {
                captured_primary = Some(err);
                Failure::LocalCapture
            },
            |_| Failure::SelectedLocalCapture,
        );
        assert_eq!(result, Err(Failure::LocalCapture));
        assert_eq!(captured_primary, Some("primary-comm-error"));
        assert_eq!(tried, vec!["Communications", "Console", "Multimedia"]);
    }

    #[test]
    fn explicit_device_selection_does_not_silently_fallback_on_failure() {
        let mut tried = Vec::new();
        let result: Result<&str, Failure> = open_with_candidates(
            Some("mic-usb-1"),
            |candidate| {
                tried.push(format!("{candidate:?}"));
                Err("device-init-failed")
            },
            |_| true,
            |_| Failure::LocalCapture,
            |_| Failure::SelectedLocalCapture,
        );
        assert_eq!(result, Err(Failure::SelectedLocalCapture));
        assert_eq!(tried, vec!["Device(\"mic-usb-1\")"]);
        assert!(Failure::SelectedLocalCapture.message().contains("改选其他麦克风"));
    }

    #[test]
    fn blank_selected_device_is_treated_as_default_selection() {
        let mut tried = Vec::new();
        let result = open_with_candidates(
            Some("   "),
            |candidate| {
                tried.push(format!("{candidate:?}"));
                match candidate {
                    EndpointCandidate::Communications => Err("comm-failed"),
                    EndpointCandidate::Console => Ok("console-client"),
                    EndpointCandidate::Multimedia | EndpointCandidate::Device(_) => {
                        Err("unexpected")
                    }
                }
            },
            |_| true,
            |_| Failure::LocalCapture,
            |_| Failure::SelectedLocalCapture,
        );
        assert_eq!(result, Ok("console-client"));
        assert_eq!(tried, vec!["Communications", "Console"]);
    }
}
