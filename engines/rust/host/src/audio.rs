use crate::{
    audio_sender, media::encoder_path, media_crypto, recovery, stream_budget::AudioLayout, wasapi,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use std::{
    ffi::c_void,
    io::ErrorKind,
    net::{IpAddr, SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    core::{Owned, HSTRING, PCSTR},
    Win32::{
        Foundation::HMODULE,
        Media::Audio::*,
        System::{Com::*, LibraryLoader::*},
    },
};
use zeroize::Zeroizing;

pub struct Worker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<Result<()>>>,
}

impl Worker {
    pub fn start(
        socket: UdpSocket,
        peer: IpAddr,
        ping: &[u8],
        key: &[u8; 16],
        key_id: u32,
        ms: u32,
        bitrate: i32,
        layout: AudioLayout,
    ) -> Result<Self> {
        let cookie: [u8; 16] = ping.try_into()?;
        let secret = Zeroizing::new(*key);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let handle = thread::Builder::new()
            .name("piulink-audio".into())
            .spawn(move || {
                socket.set_read_timeout(Some(Duration::from_millis(100)))?;
                let deadline = Instant::now() + Duration::from_secs(12);
                let mut msg = [0; 256];
                let addr = loop {
                    if worker_stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    ensure!(Instant::now() < deadline, "audio endpoint timed out");
                    match socket.recv_from(&mut msg) {
                        Ok((20, addr)) if addr.ip() == peer && msg[..16] == cookie => break addr,
                        Ok(_) => continue,
                        Err(e)
                            if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                        {
                            continue
                        }
                        Err(e) => return Err(e.into()),
                    }
                };
                transmit(
                    &socket,
                    addr,
                    &secret,
                    key_id,
                    ms,
                    bitrate,
                    layout,
                    &worker_stop,
                )
            })?;
        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }
    pub fn check(&mut self) -> Result<()> {
        if self.handle.as_ref().is_some_and(JoinHandle::is_finished) {
            self.handle
                .take()
                .unwrap()
                .join()
                .map_err(|_| anyhow!("audio worker panicked"))??;
            bail!("audio worker ended");
        }
        Ok(())
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

type Encode = unsafe extern "C" fn(*mut c_void, *const f32, i32, *mut u8, i32) -> i32;
#[cfg(test)]
#[path = "../audit/surround/roundtrip.rs"]
mod roundtrip;
type Destroy = unsafe extern "C" fn(*mut c_void);
// Moonlight reads a maximum of 1400 bytes per audio datagram. Allow for the
// longer repair header and the mandatory PKCS#7 padding on encrypted shards.
const MAX_OPUS_BYTES: usize = (1400 - 24) / 16 * 16 - 1;
struct Opus {
    bitrate: i32,
    state: *mut c_void,
    encode: Encode,
    destroy: Destroy,
    _library: Owned<HMODULE>,
}
impl Opus {
    unsafe fn open(bitrate: i32, layout: AudioLayout, ms: u32) -> Result<Self> {
        ensure!(matches!(ms, 5 | 10), "unsupported audio packet duration");
        let bitrate = bitrate.min((MAX_OPUS_BYTES as u32 * 8000 / ms) as i32);
        let path = encoder_path()?.with_file_name("opus.dll");
        let library = Owned::new(
            LoadLibraryExW(
                &HSTRING::from(path.as_os_str()),
                None,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
            .context("load opus.dll beside FFmpeg")?,
        );
        let symbol = |name: &'static [u8]| {
            GetProcAddress(*library, PCSTR::from_raw(name.as_ptr())).context("missing Opus export")
        };
        let create: unsafe extern "C" fn(
            i32,
            i32,
            i32,
            i32,
            *const u8,
            i32,
            *mut i32,
        ) -> *mut c_void = std::mem::transmute(symbol(b"opus_multistream_encoder_create\0")?);
        let ctl: unsafe extern "C" fn(*mut c_void, i32, ...) -> i32 =
            std::mem::transmute(symbol(b"opus_multistream_encoder_ctl\0")?);
        let encode: Encode = std::mem::transmute(symbol(b"opus_multistream_encode_float\0")?);
        let destroy: Destroy = std::mem::transmute(symbol(b"opus_multistream_encoder_destroy\0")?);
        let mut err = 0;
        let state = create(
            48000,
            layout.channels.into(),
            layout.streams.into(),
            layout.coupled.into(),
            layout.mapping.as_ptr(),
            2051,
            &mut err,
        );
        ensure!(!state.is_null(), "Opus encoder creation failed: {err}");
        let codec = Self {
            bitrate,
            state,
            encode,
            destroy,
            _library: library,
        };
        // Constant-size data packets allow the two FEC shards to repair ciphertext.
        ensure!(
            ctl(state, 4002, bitrate) == 0 && ctl(state, 4006, 0i32) == 0,
            "Opus CBR setup failed"
        );
        Ok(codec)
    }
}
impl Drop for Opus {
    fn drop(&mut self) {
        unsafe {
            (self.destroy)(self.state);
        }
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
extern "C" fn report_capture(_event: u32) {}

fn transmit(
    socket: &UdpSocket,
    addr: SocketAddr,
    key: &[u8; 16],
    key_id: u32,
    ms: u32,
    bitrate: i32,
    layout: AudioLayout,
    stop: &AtomicBool,
) -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    }
    let _com = Apartment;
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    let endpoint = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }?;
    let client: IAudioClient = unsafe { endpoint.Activate(CLSCTX_ALL, None) }?;
    let channels = usize::from(layout.channels);
    let mut mask = match channels {
        2 => 3,
        6 => 0x3f,
        8 => 0x63f,
        _ => bail!("unsupported WASAPI speaker count"),
    };
    unsafe {
        let mix = client.GetMixFormat()?;
        if (*mix).nChannels == u16::from(layout.channels)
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
            nChannels: layout.channels.into(),
            nSamplesPerSec: 48000,
            nAvgBytesPerSec: 48000 * 4 * u32::from(layout.channels),
            nBlockAlign: 4 * u16::from(layout.channels),
            wBitsPerSample: 32,
            cbSize: 22,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: 32,
        },
        dwChannelMask: mask,
        SubFormat: windows::core::GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71),
    };
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            500000,
            0,
            &format.Format,
            None,
        )
    }
    .context("WASAPI loopback")?;
    let input: IAudioCaptureClient = unsafe { client.GetService() }?;
    let opus = unsafe { Opus::open(bitrate, layout, ms) }?;
    let samples = ms as usize * 48;
    let frame_values = samples * channels;
    let mut pcm =
        vec![0f32; (unsafe { client.GetBufferSize() }? as usize + samples * 2) * channels];
    let mut used = 0;
    let mut enc = [0u8; MAX_OPUS_BYTES];
    let mut rtp = [0; 12];
    let mut seq = 0u16;
    let mut pts = 0u32;
    let mut shards = [[0u8; 1440]; 6];
    let period = Duration::from_millis(ms.into());
    let mut next = Instant::now() + Duration::from_millis(20);
    unsafe { client.Start() }?;
    eprintln!("Audio: WASAPI rendering endpoint, 48 kHz {channels}-channel Opus at {} bps, {ms} ms, encrypted RTP", opus.bitrate);
    while !stop.load(Ordering::Acquire) {
        thread::sleep(next.saturating_duration_since(Instant::now()));
        next += period;
        if next < Instant::now() {
            next = Instant::now() + period;
        }
        ensure!(
            unsafe {
                wasapi::drain(
                    &input,
                    layout.channels.into(),
                    &mut pcm,
                    &mut used,
                    report_capture,
                )
            } == 0,
            "WASAPI capture interrupted"
        );
        if used < frame_values {
            pcm[used..frame_values].fill(0.0);
        }
        let n = unsafe {
            (opus.encode)(
                opus.state,
                pcm.as_ptr(),
                samples as i32,
                enc.as_mut_ptr(),
                enc.len() as i32,
            )
        };
        ensure!(n > 0, "Opus encode failed: {n}");
        if used > frame_values {
            pcm.copy_within(frame_values..used, 0);
        }
        used = used.saturating_sub(frame_values);
        let last = seq;
        let timestamp = pts;
        let index = (last % 4) as usize;
        let mut iv = [0; 16];
        audio_sender::pl_audio_iv(&mut iv, key_id, last);
        let data = &mut shards[index];
        let bytes = unsafe {
            media_crypto::pl_opus_crypt(
                key.as_ptr(),
                16,
                iv.as_ptr(),
                true,
                enc.as_ptr(),
                n as usize,
                data.as_mut_ptr(),
                data.len(),
            )
        };
        ensure!(bytes > 0, "audio encryption failed");
        let bytes = bytes as usize;
        let repair = audio_sender::pl_audio_data(&mut rtp, &mut seq, &mut pts, ms);
        let mut packet = [0; 1464];
        packet[..12].copy_from_slice(&rtp);
        packet[12..12 + bytes].copy_from_slice(&data[..bytes]);
        socket.send_to(&packet[..12 + bytes], addr)?;
        if repair {
            let ptrs = shards.each_mut().map(|s| s.as_mut_ptr());
            ensure!(
                unsafe { recovery::pl_audio_encode(ptrs.as_ptr(), bytes as u32) } == 0,
                "audio FEC failed"
            );
            for i in 0..2 {
                let mut header = [0; 24];
                audio_sender::pl_audio_parity(&mut header, last, timestamp, ms, i as u8);
                packet[..24].copy_from_slice(&header);
                packet[24..24 + bytes].copy_from_slice(&shards[4 + i][..bytes]);
                socket.send_to(&packet[..24 + bytes], addr)?;
            }
        }
    }
    unsafe { client.Stop() }?;
    Ok(())
}
