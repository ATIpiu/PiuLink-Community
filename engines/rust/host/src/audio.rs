use crate::{
    audio_sender, media::encoder_path, media_crypto, recovery, stream_budget::AudioLayout,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use std::{
    ffi::{c_char, c_void, CStr},
    io,
    net::{SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    core::{Owned, HSTRING, PCSTR},
    Win32::{
        Foundation::{HANDLE, HMODULE},
        System::{
            Com::*,
            LibraryLoader::*,
            Threading::{AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW},
        },
    },
};
use zeroize::Zeroizing;

pub(crate) fn clone_route(route: &crate::audio_route::Route) -> crate::audio_route::Route {
    crate::audio_route::Route {
        sinks: route.sinks.clone(),
        local_playback: route.local_playback,
        continuous: route.continuous,
        ownership: route.ownership.clone(),
    }
}

struct EndpointGuard {
    endpoint: Option<crate::media_udp::Endpoint>,
    slot: Arc<Mutex<Option<crate::media_udp::Endpoint>>>,
}

impl EndpointGuard {
    fn new(
        endpoint: crate::media_udp::Endpoint,
        slot: Arc<Mutex<Option<crate::media_udp::Endpoint>>>,
    ) -> Self {
        Self {
            endpoint: Some(endpoint),
            slot,
        }
    }

    fn as_ref(&self) -> &crate::media_udp::Endpoint {
        self.endpoint
            .as_ref()
            .expect("endpoint present while worker is active")
    }
}

impl Drop for EndpointGuard {
    fn drop(&mut self) {
        if let Some(endpoint) = self.endpoint.take() {
            if let Ok(mut guard) = self.slot.lock() {
                *guard = Some(endpoint);
            }
        }
    }
}

pub struct Worker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<Result<()>>>,
}

pub struct RecoverableWorker {
    inner: Worker,
    endpoint_slot: Arc<Mutex<Option<crate::media_udp::Endpoint>>>,
    learned_addr: Arc<Mutex<Option<SocketAddr>>>,
    started_at: Instant,
}

impl RecoverableWorker {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        endpoint: crate::media_udp::Endpoint,
        key: &[u8; 16],
        key_id: u32,
        ms: u32,
        bitrate: i32,
        layout: AudioLayout,
        route: crate::audio_route::Route,
        qos: bool,
        deadline: crate::session_timeout::Deadline,
        known_addr: Option<SocketAddr>,
    ) -> std::result::Result<Self, (crate::media_udp::Endpoint, anyhow::Error)> {
        let secret = Zeroizing::new(*key);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let endpoint_slot = Arc::new(Mutex::new(None));
        let learned_addr = Arc::new(Mutex::new(known_addr));
        let worker_addr = learned_addr.clone();
        let started_at = Instant::now();
        let worker_guard = EndpointGuard::new(endpoint, endpoint_slot.clone());
        let handle = thread::Builder::new().name("piulink-audio".into()).spawn(move || {
            let guard = worker_guard;
            let ep = guard.as_ref();
            let addr = match known_addr {
                Some(addr) => addr,
                None => loop {
                    if worker_stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    let Some(timeout) = endpoint_poll_timeout(deadline, Instant::now()) else {
                        bail!("audio endpoint timed out");
                    };
                    match ep.wait(timeout)? {
                        Some(addr) => {
                            ensure!(!deadline.expired(), "audio endpoint timed out");
                            if let Ok(mut slot) = worker_addr.lock() {
                                *slot = Some(addr);
                            }
                            break addr;
                        }
                        None => continue,
                    }
                },
            };
            let socket = ep.socket();
            let _flow = crate::traffic_qos::Flow::enable(
                socket,
                addr,
                crate::traffic_qos::Traffic::Audio,
                qos,
            );
            transmit(
                socket,
                addr,
                &secret,
                key_id,
                ms,
                bitrate,
                layout,
                route,
                &worker_stop,
            )
        });
        match handle {
            Ok(handle) => Ok(Self {
                inner: Worker {
                    stop,
                    handle: Some(handle),
                },
                endpoint_slot,
                learned_addr,
                started_at,
            }),
            Err(error) => {
                // `EndpointGuard` was constructed before `spawn`, so dropping the
                // unstarted closure returns `endpoint` to `endpoint_slot`.
                let ep = endpoint_slot
                    .lock()
                    .ok()
                    .and_then(|mut slot| slot.take());
                match ep {
                    Some(ep) => Err((ep, error.into())),
                    None => unreachable!("EndpointGuard returns endpoint when spawn closure drops"),
                }
            }
        }
    }

    pub fn started_at(&self) -> Instant {
        self.started_at
    }

    pub fn check(&mut self) -> Result<()> {
        self.inner.check()
    }

    /// Retrieves the worker's `Endpoint` and last learned client address after the worker
    /// thread has finished (normal exit, error, or panic). Call after `check()` returns `Err`.
    pub fn take_recovered(&mut self) -> (Option<crate::media_udp::Endpoint>, Option<SocketAddr>) {
        if let Some(handle) = self.inner.handle.take() {
            self.inner.stop.store(true, Ordering::Release);
            handle.thread().unpark();
            let _ = handle.join();
        }
        let endpoint = self
            .endpoint_slot
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let addr = self.learned_addr.lock().ok().and_then(|slot| *slot);
        (endpoint, addr)
    }
}

impl Worker {
    pub fn start(
        endpoint: crate::media_udp::Endpoint,
        key: &[u8; 16],
        key_id: u32,
        ms: u32,
        bitrate: i32,
        layout: AudioLayout,
        route: crate::audio_route::Route,
        qos: bool,
        deadline: crate::session_timeout::Deadline,
    ) -> Result<Self> {
        let secret = Zeroizing::new(*key);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let handle = thread::Builder::new()
            .name("piulink-audio".into())
            .spawn(move || {
                let addr = loop {
                    if worker_stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    let Some(timeout) = endpoint_poll_timeout(deadline, Instant::now()) else {
                        bail!("audio endpoint timed out");
                    };
                    match endpoint.wait(timeout)? {
                        Some(addr) => {
                            ensure!(!deadline.expired(), "audio endpoint timed out");
                            break addr;
                        }
                        None => continue,
                    }
                };
                let socket = endpoint.socket();
                let _flow = crate::traffic_qos::Flow::enable(
                    socket, addr, crate::traffic_qos::Traffic::Audio, qos,
                );
                transmit(
                    socket,
                    addr,
                    &secret,
                    key_id,
                    ms,
                    bitrate,
                    layout,
                    route,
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

fn endpoint_poll_timeout(
    deadline: crate::session_timeout::Deadline,
    now: Instant,
) -> Option<Duration> {
    let remaining = deadline
        .remaining_at(now)
        .min(Duration::from_millis(100));
    (!remaining.is_zero()).then_some(remaining)
}

pub(super) fn packet_duration_samples(ms: u32) -> Result<usize> {
    ensure!(matches!(ms, 5 | 10 | 20 | 40 | 60), "unsupported audio packet duration");
    Ok(ms as usize * 48)
}

struct AudioPacer {
    next: Instant,
    period: Duration,
    timer: Option<crate::windows_timer::Timer>,
}

impl AudioPacer {
    fn new(start: Instant, period: Duration) -> Self {
        Self {
            next: start,
            period,
            timer: crate::windows_timer::Timer::open().ok(),
        }
    }

    fn delay(&self, now: Instant) -> Duration {
        self.next.saturating_duration_since(now)
    }

    fn wait_until_due(&self, stop: &AtomicBool) -> bool {
        const HIGH_RES_WINDOW: Duration = Duration::from_millis(20);
        while !stop.load(Ordering::Acquire) {
            let delay = self.delay(Instant::now());
            if delay.is_zero() {
                return true;
            }
            if let Some(timer) = self.timer.as_ref() {
                if delay > HIGH_RES_WINDOW {
                    // Use park_timeout for the coarse part so Worker::drop unpark() wakes immediately.
                    thread::park_timeout(delay - HIGH_RES_WINDOW);
                } else if timer.wait_until(self.next).is_err() {
                    thread::park_timeout(delay);
                }
            } else {
                // Unparking cancels packet pacing without changing the normal deadline.
                thread::park_timeout(delay);
            }
        }
        false
    }

    fn advance(&mut self, now: Instant) {
        let next = self.next + self.period;
        // Preserve phase across small OS scheduler jitter so the sender clock does
        // not drift behind WASAPI's 48 kHz rate; rebase only after large stalls.
        let stall_threshold = (self.period * 2).max(Duration::from_millis(20));
        self.next = if now.saturating_duration_since(self.next) >= stall_threshold {
            now + self.period
        } else {
            next
        };
    }
}

#[cfg(test)]
mod timeout_tests {
    use super::*;

    #[test]
    fn accepts_opus_integer_frame_durations_and_rejects_unsupported_lengths() {
        for (ms, samples) in [(5, 240), (10, 480), (20, 960), (40, 1920), (60, 2880)] {
            assert_eq!(packet_duration_samples(ms).unwrap(), samples);
        }
        for ms in [0, 1, 2, 15, 30, 80] {
            assert!(packet_duration_samples(ms).is_err(), "unexpectedly accepted {ms} ms");
        }
    }

    #[test]
    fn audio_cookie_poll_never_exceeds_timeout_or_one_hundred_milliseconds() {
        let start = Instant::now();
        let short = crate::session_timeout::Deadline::at(start, Duration::from_millis(1));
        assert_eq!(
            endpoint_poll_timeout(short, start),
            Some(Duration::from_millis(1))
        );
        let long = crate::session_timeout::Deadline::at(start, Duration::from_secs(1));
        assert_eq!(
            endpoint_poll_timeout(long, start),
            Some(Duration::from_millis(100))
        );
        assert_eq!(endpoint_poll_timeout(short, start + Duration::from_millis(1)), None);
    }

    #[test]
    fn first_audio_capture_is_immediate_then_keeps_packet_pacing_without_catch_up() {
        let start = Instant::now();
        let period = Duration::from_millis(10);
        let mut pacer = AudioPacer::new(start, period);
        assert_eq!(pacer.delay(start), Duration::ZERO);
        pacer.advance(start);
        assert_eq!(pacer.delay(start), period);
        pacer.advance(start + Duration::from_millis(35));
        assert_eq!(pacer.delay(start + Duration::from_millis(35)), period);
    }

    #[test]
    fn small_scheduler_jitter_preserves_phase_without_clock_drift() {
        let start = Instant::now();
        let period = Duration::from_millis(5);
        let mut pacer = AudioPacer::new(start, period);
        pacer.advance(start);
        assert_eq!(pacer.delay(start), Duration::from_millis(5));
        // Waking 6ms late (< 20ms stall threshold) preserves the 5ms grid instead of rebasing.
        let jittered = start + Duration::from_millis(11);
        pacer.advance(jittered);
        assert_eq!(pacer.delay(start + Duration::from_millis(9)), Duration::from_millis(1));
    }

    #[test]
    fn stopping_worker_interrupts_a_pending_packet_deadline() {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let (enter, entered) = std::sync::mpsc::channel();
        let (complete, completed) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            let pacer = AudioPacer::new(
                Instant::now() + Duration::from_secs(5), Duration::from_millis(60),
            );
            enter.send(()).unwrap();
            complete.send(pacer.wait_until_due(&stopped)).unwrap();
        });
        entered.recv().unwrap();
        stop.store(true, Ordering::Release);
        worker.thread().unpark();
        let sent = completed.recv_timeout(Duration::from_secs(1)).unwrap();
        worker.join().unwrap();
        assert!(!sent);
    }

    #[test]
    fn fec_shard_len_requires_four_matching_nonzero_shards() {
        assert_eq!(fec_shard_len(&[160, 160, 160, 160]), Some(160));
        assert_eq!(fec_shard_len(&[0, 0, 0, 0]), None);
        assert_eq!(fec_shard_len(&[160, 160, 144, 160]), None);
        assert_eq!(fec_shard_len(&[160, 0, 160, 160]), None);
    }

    #[test]
    fn send_audio_udp_retries_interrupted_once_and_ignores_transient_errors() {
        let mut attempts = 0usize;
        send_audio_udp_with(|| {
            attempts += 1;
            if attempts == 1 {
                Err(io::Error::from(io::ErrorKind::Interrupted))
            } else {
                Ok(64)
            }
        })
        .unwrap();
        assert_eq!(attempts, 2);

        for kind in [
            io::ErrorKind::WouldBlock,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::ConnectionRefused,
        ] {
            send_audio_udp_with(|| Err(io::Error::from(kind))).unwrap();
        }
        for code in [10040, 10051, 10054, 10055, 10065] {
            send_audio_udp_with(|| Err(io::Error::from_raw_os_error(code))).unwrap();
        }

        let fatal = send_audio_udp_with(|| Err(io::Error::from(io::ErrorKind::InvalidInput)))
            .unwrap_err();
        assert_eq!(fatal.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn endpoint_guard_returns_endpoint_on_error_and_panic_and_preserves_learned_addr() {
        let network = crate::media_udp::MediaUdp::default();
        let host: crate::listener::HostAddress = "127.0.0.1".parse().unwrap();
        let ep = network
            .subscribe(host.with_port(0), host, *b"audio-recover-01", true)
            .unwrap();
        let fixed = ep.socket().local_addr().unwrap();
        let slot = Arc::new(Mutex::new(None));
        let learned = Arc::new(Mutex::new(None));
        let fake_client: SocketAddr = "127.0.0.1:41234".parse().unwrap();

        let worker_guard = EndpointGuard::new(ep, slot.clone());
        let worker_learned = learned.clone();
        let handle = thread::spawn(move || -> Result<()> {
            let _guard = worker_guard;
            *worker_learned.lock().unwrap() = Some(fake_client);
            panic!("simulated audio worker panic");
        });
        let mut recoverable = RecoverableWorker {
            inner: Worker {
                stop: Arc::new(AtomicBool::new(false)),
                handle: Some(handle),
            },
            endpoint_slot: slot,
            learned_addr: learned,
            started_at: Instant::now(),
        };
        while !recoverable.inner.handle.as_ref().unwrap().is_finished() {
            thread::yield_now();
        }
        assert!(recoverable.check().is_err());
        let (recovered_ep, recovered_addr) = recoverable.take_recovered();
        let recovered_ep = recovered_ep.expect("endpoint must be returned after panic");
        assert_eq!(recovered_ep.socket().local_addr().unwrap(), fixed);
        assert_eq!(recovered_addr, Some(fake_client));

        // While recovered endpoint is alive, duplicate cookie subscription is rejected.
        assert!(network
            .subscribe(fixed, host, *b"audio-recover-01", true)
            .is_err());
        // Dropping the recovered endpoint unregisters the cookie cleanly.
        drop(recovered_ep);
        let _rebound = network
            .subscribe(fixed, host, *b"audio-recover-01", true)
            .unwrap();
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            h.thread().unpark();
            let _ = h.join();
        }
    }
}

type Encode = unsafe extern "C" fn(*mut c_void, *const f32, i32, *mut u8, i32) -> i32;
#[cfg(test)]
#[path = "tests/surround_roundtrip.rs"]
mod roundtrip;
#[cfg(test)]
#[path = "tests/opus_worker.rs"]
mod encode_error;
type Destroy = unsafe extern "C" fn(*mut c_void);
// Moonlight reads a maximum of 1400 bytes per audio datagram. Allow for the
// longer repair header and the mandatory PKCS#7 padding on encrypted shards.
const MAX_OPUS_BYTES: usize = (1400 - 24) / 16 * 16 - 1;
struct Opus {
    bitrate: i32,
    channels: u8,
    state: *mut c_void,
    encode: Encode,
    describe: unsafe extern "C" fn(i32) -> *const c_char,
    destroy: Destroy,
    _library: Owned<HMODULE>,
}
impl Opus {
    unsafe fn open(bitrate: i32, layout: AudioLayout, ms: u32) -> Result<Self> {
        packet_duration_samples(ms)?;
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
        let describe = std::mem::transmute(symbol(b"opus_strerror\0")?);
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
            channels: layout.channels,
            state,
            encode,
            describe,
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

struct ProAudio(HANDLE);
impl ProAudio {
    fn attach() -> Option<Self> {
        let mut index = 0;
        match unsafe { AvSetMmThreadCharacteristicsW(windows::core::w!("Pro Audio"), &mut index) } {
            Ok(handle) => Some(Self(handle)),
            Err(error) => {
                eprintln!("Audio: Pro Audio MMCSS unavailable: {error}");
                None
            }
        }
    }
}
impl Drop for ProAudio {
    fn drop(&mut self) {
        if let Err(error) = unsafe { AvRevertMmThreadCharacteristics(self.0) } {
            eprintln!("Audio: releasing Pro Audio MMCSS: {error}");
        }
    }
}

fn transmit(
    socket: &UdpSocket,
    addr: SocketAddr,
    key: &[u8; 16],
    key_id: u32,
    ms: u32,
    bitrate: i32,
    layout: AudioLayout,
    route: crate::audio_route::Route,
    stop: &AtomicBool,
) -> Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
    }
    let _com = Apartment;
    let channels = usize::from(layout.channels);
    let opus = unsafe { Opus::open(bitrate, layout, ms) }?;
    let samples = packet_duration_samples(ms)?;
    let continuous = route.continuous;
    let preferred_sink = route.sinks.physical.clone();
    let mut output = route.acquire(layout.channels)?;
    let _pro_audio = ProAudio::attach();
    let mut capture = crate::audio_capture::Loopback::new_with_route_restorer(
        layout.channels,
        samples,
        continuous,
        preferred_sink,
        move || output.restore_stream_output(),
    );
    // Shared-mode WASAPI loopback delivers in 10 ms device periods (480 frames = 2x 5 ms).
    // Keep the event wait timeout safely above one device period so WaitForSingleObjectEx
    // never times out between normal callbacks and injects 100 Hz silence holes.
    let event_timeout_ms = if continuous { ms.max(30).clamp(30, 60) } else { 50 };
    eprintln!("Audio: WASAPI rendering endpoint (event-driven single-clock), 48 kHz {channels}-channel Opus at {} bps, {ms} ms, encrypted RTP (continuous={continuous})", opus.bitrate);
    send_frames_event_driven(socket, addr, key, key_id, ms, &opus, stop, |pcm| {
        capture.read_event_driven(pcm, event_timeout_ms, || Ok(false))
    })
}

fn is_transient_audio_udp_error(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::WouldBlock
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::NetworkDown
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
    ) {
        return true;
    }
    #[cfg(windows)]
    if matches!(
        error.raw_os_error(),
        Some(
            996 | 997
                | 10035
                | 10036
                | 10037
                | 10040
                | 10050
                | 10051
                | 10052
                | 10053
                | 10054
                | 10055
                | 10061
                | 10065
        )
    ) {
        return true;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if matches!(
        error.raw_os_error(),
        Some(
            libc::ENOBUFS
                | libc::ENETUNREACH
                | libc::EHOSTUNREACH
                | libc::ENETDOWN
                | libc::ECONNREFUSED
                | libc::ECONNRESET
                | libc::EMSGSIZE
        )
    ) {
        return true;
    }
    false
}

fn send_audio_udp_with(mut send: impl FnMut() -> io::Result<usize>) -> io::Result<()> {
    let mut retried_interrupted = false;
    loop {
        match send() {
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted && !retried_interrupted => {
                retried_interrupted = true;
            }
            Err(error)
                if error.kind() == io::ErrorKind::Interrupted
                    || is_transient_audio_udp_error(&error) =>
            {
                return Ok(());
            }
            Err(error) => return Err(error),
        }
    }
}

fn send_audio_udp(socket: &UdpSocket, packet: &[u8], addr: SocketAddr) -> Result<()> {
    send_audio_udp_with(|| socket.send_to(packet, addr)).context("sending audio datagram")
}

fn fec_shard_len(lens: &[usize; 4]) -> Option<usize> {
    let first = lens[0];
    (first > 0 && lens.iter().all(|&len| len == first)).then_some(first)
}

fn send_frames_event_driven(
    socket: &UdpSocket,
    addr: SocketAddr,
    key: &[u8; 16],
    key_id: u32,
    ms: u32,
    opus: &Opus,
    stop: &AtomicBool,
    mut read: impl FnMut(&mut [f32]) -> bool,
) -> Result<()> {
    let samples = packet_duration_samples(ms)?;
    let mut pcm = vec![0f32; samples * usize::from(opus.channels)];
    let mut enc = [0u8; MAX_OPUS_BYTES];
    let mut rtp = [0; 12];
    let mut seq = 0u16;
    let mut pts = 0u32;
    let mut shards = [[0u8; 1440]; 6];
    let mut shard_lens = [0usize; 4];
    let mut fec_mismatch_logged = false;
    let mut fast_empty_reads: u32 = 0;
    let mut spin_warned = false;

    while !stop.load(Ordering::Acquire) {
        let iter_start = Instant::now();
        if !read(&mut pcm) {
            if iter_start.elapsed() < Duration::from_millis(2) {
                fast_empty_reads = fast_empty_reads.saturating_add(1);
                if fast_empty_reads >= 50 && !spin_warned {
                    spin_warned = true;
                    eprintln!(
                        "Audio: event-driven capture returned empty rapidly ({fast_empty_reads} times); backing off to avoid busy-spin"
                    );
                }
                thread::sleep(Duration::from_millis(1));
            } else {
                fast_empty_reads = 0;
            }
            continue;
        }
        fast_empty_reads = 0;
        encode_and_send_frame(
            socket,
            addr,
            key,
            key_id,
            ms,
            samples,
            opus,
            &pcm,
            &mut enc,
            &mut rtp,
            &mut seq,
            &mut pts,
            &mut shards,
            &mut shard_lens,
            &mut fec_mismatch_logged,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn encode_and_send_frame(
    socket: &UdpSocket,
    addr: SocketAddr,
    key: &[u8; 16],
    key_id: u32,
    ms: u32,
    samples: usize,
    opus: &Opus,
    pcm: &[f32],
    enc: &mut [u8; MAX_OPUS_BYTES],
    rtp: &mut [u8; 12],
    seq: &mut u16,
    pts: &mut u32,
    shards: &mut [[u8; 1440]; 6],
    shard_lens: &mut [usize; 4],
    fec_mismatch_logged: &mut bool,
) -> Result<()> {
    let n = unsafe {
        (opus.encode)(
            opus.state,
            pcm.as_ptr(),
            samples as i32,
            enc.as_mut_ptr(),
            enc.len() as i32,
        )
    };
    if n < 0 {
        let description = unsafe { CStr::from_ptr((opus.describe)(n)) }.to_string_lossy();
        bail!("Opus encode failed ({n}): {description}");
    }
    ensure!(n > 0, "Opus encoder returned an empty packet");
    let last = *seq;
    let timestamp = *pts;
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
    shard_lens[index] = bytes;
    let repair = audio_sender::pl_audio_data(rtp, seq, pts, ms);
    let mut packet = [0; 1464];
    packet[..12].copy_from_slice(rtp);
    packet[12..12 + bytes].copy_from_slice(&data[..bytes]);
    send_audio_udp(socket, &packet[..12 + bytes], addr)?;
    if repair {
        if let Some(fec_bytes) = fec_shard_len(shard_lens) {
            let ptrs = shards.each_mut().map(|s| s.as_mut_ptr());
            ensure!(
                unsafe { recovery::pl_audio_encode(ptrs.as_ptr(), fec_bytes as u32) } == 0,
                "audio FEC failed"
            );
            for i in 0..2 {
                let mut header = [0; 24];
                audio_sender::pl_audio_parity(&mut header, last, timestamp, ms, i as u8);
                packet[..24].copy_from_slice(&header);
                packet[24..24 + fec_bytes].copy_from_slice(&shards[4 + i][..fec_bytes]);
                send_audio_udp(socket, &packet[..24 + fec_bytes], addr)?;
            }
        } else if !*fec_mismatch_logged {
            *fec_mismatch_logged = true;
            eprintln!(
                "Audio: skipping RS FEC parity for mismatched shard lengths {shard_lens:?}"
            );
        }
        *shard_lens = [0; 4];
    }
    Ok(())
}

#[cfg(test)]
fn send_frames(
    socket: &UdpSocket,
    addr: SocketAddr,
    key: &[u8; 16],
    key_id: u32,
    ms: u32,
    opus: &Opus,
    stop: &AtomicBool,
    mut read: impl FnMut(&mut [f32]) -> bool,
) -> Result<()> {
    let samples = packet_duration_samples(ms)?;
    let mut pcm = vec![0f32; samples * usize::from(opus.channels)];
    let mut enc = [0u8; MAX_OPUS_BYTES];
    let mut rtp = [0; 12];
    let mut seq = 0u16;
    let mut pts = 0u32;
    let mut shards = [[0u8; 1440]; 6];
    let mut shard_lens = [0usize; 4];
    let mut fec_mismatch_logged = false;
    let period = Duration::from_millis(ms.into());
    let mut pacer = AudioPacer::new(Instant::now(), period);

    while pacer.wait_until_due(stop) {
        pacer.advance(Instant::now());
        if !read(&mut pcm) {
            continue;
        }
        encode_and_send_frame(
            socket,
            addr,
            key,
            key_id,
            ms,
            samples,
            opus,
            &pcm,
            &mut enc,
            &mut rtp,
            &mut seq,
            &mut pts,
            &mut shards,
            &mut shard_lens,
            &mut fec_mismatch_logged,
        )?;
    }

    Ok(())
}
