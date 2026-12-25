//! Pure-Rust PiuLink Android phone Host protocol core (zero C/OpenSSL dependencies).

// Re-export shared wire modules from `piulink-wire` so crate-relative paths in
// reused host modules resolve without duplicating `#[no_mangle]` symbols.
pub(crate) use piulink_wire::{
    annexb, announce, audio_sender, fec, keyboard, media_crypto, pairing as wire_pairing, recovery,
    rtsp_record, video_header,
};

pub(crate) mod video_cipher {
    use aes_gcm::{
        aead::{AeadInPlace, KeyInit},
        Aes128Gcm, Nonce, Tag,
    };

    pub struct VideoCipher {
        aes: Aes128Gcm,
        counter: u64,
    }

    impl VideoCipher {
        pub fn new(key: &[u8]) -> Option<Self> {
            Some(Self {
                aes: Aes128Gcm::new_from_slice(key).ok()?,
                counter: 0,
            })
        }

        pub(crate) fn seal(&mut self, frame: u32, header: &mut [u8; 32], body: &mut [u8]) -> bool {
            let seq = self.counter;
            let Some(next) = seq.checked_add(1) else {
                return false;
            };
            self.counter = next;
            let mut nonce = [0u8; 12];
            nonce[..8].copy_from_slice(&seq.to_le_bytes());
            nonce[11] = b'V';
            let Ok(tag) =
                self.aes
                    .encrypt_in_place_detached(Nonce::from_slice(&nonce), b"", body)
            else {
                return false;
            };
            header[..12].copy_from_slice(&nonce);
            header[12..16].copy_from_slice(&frame.to_le_bytes());
            header[16..].copy_from_slice(&tag);
            true
        }

        #[allow(dead_code)]
        pub fn open(&self, record: &mut [u8]) -> bool {
            if record.len() < 32 || record[8..12] != [0, 0, 0, b'V'] {
                return false;
            }
            let (header, body) = record.split_at_mut(32);
            self.aes
                .decrypt_in_place_detached(
                    Nonce::from_slice(&header[..12]),
                    b"",
                    body,
                    Tag::from_slice(&header[16..]),
                )
                .is_ok()
        }
    }
}

#[allow(dead_code)]
#[path = "../../wire/host_address.rs"]
pub(crate) mod listener;
#[allow(dead_code)]
#[path = "../../wire/macos_video_block.rs"]
pub(crate) mod video_block;
#[allow(dead_code)]
#[path = "../../wire/rtsp_setup_target.rs"]
pub(crate) mod rtsp_setup_target;
#[allow(dead_code)]
#[path = "../../wire/video_fec.rs"]
pub(crate) mod video_fec;
#[allow(dead_code)]
#[path = "../../wire/video_sender.rs"]
pub(crate) mod video_sender;

#[allow(dead_code)]
#[path = "../../../host/src/codec_support.rs"]
pub(crate) mod codec_support;
#[allow(dead_code)]
#[path = "../../../host/src/pointer_packet.rs"]
pub(crate) mod pointer_packet;
#[allow(dead_code)]
#[path = "../../../host/src/portable_video.rs"]
pub(crate) mod portable_video;
#[allow(dead_code)]
#[path = "../../../host/src/rtsp_request.rs"]
pub(crate) mod rtsp_request;

pub mod companion;
pub mod http_server;
pub mod identity;
pub mod rtsp_stream;
pub mod types;

pub use types::{HostConfig, HostEvent, HostStatus};

use anyhow::{bail, ensure, Result};
use identity::HostIdentity;
use rtsp_stream::{bind_tcp_reusable, RtspStreamManager};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const PIN_TIMEOUT: Duration = Duration::from_secs(60);
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_EVENT_QUEUE: usize = 512;
const DEFAULT_COMPANION_PORT: u16 = 48011;

struct PendingApproval {
    client_name: String,
    outcome: Option<bool>,
}

#[derive(Default)]
pub(crate) struct ApprovalGate {
    state: Mutex<Option<PendingApproval>>,
    cv: Condvar,
}

impl ApprovalGate {
    pub(crate) fn request_approval(
        &self,
        client_name: &str,
        fingerprint: &str,
        host: &HostState,
    ) -> Option<bool> {
        let mut guard = self.state.lock().unwrap();
        *guard = Some(PendingApproval {
            client_name: client_name.to_owned(),
            outcome: None,
        });
        host.push_event(HostEvent::ApprovalRequested {
            client_name: client_name.to_owned(),
            fingerprint: fingerprint.to_owned(),
        });
        let deadline = Instant::now() + APPROVAL_TIMEOUT;
        loop {
            if host.stop.load(Ordering::Acquire) {
                *guard = None;
                return None;
            }
            if let Some(pending) = guard.as_ref() {
                if let Some(decision) = pending.outcome {
                    *guard = None;
                    return Some(decision);
                }
            } else {
                return None;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                *guard = None;
                return None;
            }
            let (new_guard, _) = self
                .cv
                .wait_timeout(guard, remaining.min(Duration::from_millis(100)))
                .unwrap();
            guard = new_guard;
        }
    }

    pub(crate) fn decide(&self, allow: bool) -> Result<()> {
        let mut guard = self.state.lock().unwrap();
        let Some(pending) = guard.as_mut() else {
            bail!("no pending approval request");
        };
        pending.outcome = Some(allow);
        self.cv.notify_all();
        Ok(())
    }

    pub(crate) fn cancel(&self) {
        let mut guard = self.state.lock().unwrap();
        if let Some(pending) = guard.as_mut() {
            pending.outcome = Some(false);
        }
        self.cv.notify_all();
    }

    pub(crate) fn pending_client_name(&self) -> Option<String> {
        self.state
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| p.client_name.clone())
    }
}

struct PendingPin {
    client_name: String,
    outcome: Option<std::result::Result<String, ()>>,
}

#[derive(Default)]
pub(crate) struct PinGate {
    state: Mutex<Option<PendingPin>>,
    cv: Condvar,
}

impl PinGate {
    pub(crate) fn request_pin(
        &self,
        client_name: &str,
        unique_id: &str,
        host: &HostState,
    ) -> Option<String> {
        let mut guard = self.state.lock().unwrap();
        // Cancel any stale pending PIN prompt before starting a new one.
        *guard = Some(PendingPin {
            client_name: client_name.to_owned(),
            outcome: None,
        });
        host.push_event(HostEvent::PinRequested {
            client_name: client_name.to_owned(),
            unique_id: unique_id.to_owned(),
        });

        let deadline = Instant::now() + PIN_TIMEOUT;
        loop {
            if host.stop.load(Ordering::Acquire) {
                *guard = None;
                return None;
            }
            if let Some(pending) = guard.as_ref() {
                if let Some(outcome) = &pending.outcome {
                    let result = outcome.clone().ok();
                    *guard = None;
                    return result;
                }
            } else {
                return None;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                *guard = None;
                return None;
            }
            let wait = remaining.min(Duration::from_millis(100));
            let (new_guard, _) = self.cv.wait_timeout(guard, wait).unwrap();
            guard = new_guard;
        }
    }

    pub(crate) fn submit(&self, pin: &str) -> Result<()> {
        ensure!(
            pin.len() == 4 && pin.bytes().all(|b| b.is_ascii_digit()),
            "PIN must be 4 ASCII digits"
        );
        let mut guard = self.state.lock().unwrap();
        let Some(pending) = guard.as_mut() else {
            bail!("no pending PIN request");
        };
        pending.outcome = Some(Ok(pin.to_owned()));
        self.cv.notify_all();
        Ok(())
    }

    pub(crate) fn cancel(&self) {
        let mut guard = self.state.lock().unwrap();
        if let Some(pending) = guard.as_mut() {
            pending.outcome = Some(Err(()));
        }
        self.cv.notify_all();
    }

    pub(crate) fn pending_client_name(&self) -> Option<String> {
        self.state
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| p.client_name.clone())
    }
}

pub struct HostState {
    pub(crate) config: HostConfig,
    pub(crate) identity: HostIdentity,
    pub(crate) companion_port: u16,
    pub(crate) stop: AtomicBool,
    pub(crate) text_focus: AtomicBool,
    pub(crate) hevc_supported: AtomicBool,
    pub(crate) screen: RwLock<(u32, u32, u32)>,
    pub(crate) events: Mutex<VecDeque<HostEvent>>,
    pub(crate) clipboard: Mutex<(String, u64)>,
    pub(crate) video_frames_sent: AtomicU64,
    pub(crate) audio_frames_sent: AtomicU64,
    pub(crate) input_events_received: AtomicU64,
    pub(crate) last_error: Mutex<Option<String>>,
    pub(crate) pin_gate: PinGate,
    pub(crate) approval_gate: ApprovalGate,
    pub rtsp_manager: Arc<RtspStreamManager>,
}

impl HostState {
    pub(crate) fn push_event(&self, event: HostEvent) {
        let mut q = self.events.lock().unwrap();
        if q.len() >= MAX_EVENT_QUEUE {
            q.pop_front();
        }
        q.push_back(event);
    }

    pub(crate) fn snapshot_status(&self, running: bool) -> HostStatus {
        let (screen_width, screen_height, refresh_hz) = *self.screen.read().unwrap();
        let http_port = self.config.base_port;
        HostStatus {
            running,
            device_name: self.config.device_name.clone(),
            host_id: self.identity.unique_id.clone(),
            fingerprint: self.identity.fingerprint.clone(),
            http_port,
            https_port: http_port.saturating_sub(5),
            rtsp_port: http_port + 21,
            companion_port: self.companion_port,
            local_ip: detect_local_ip(),
            screen_width,
            screen_height,
            refresh_hz,
            active_session: self.rtsp_manager.is_session_active(),
            access_password: self.identity.access_password(),
            pending_pin_client: self.pin_gate.pending_client_name(),
            pending_approval_client: self.approval_gate.pending_client_name(),
            paired_count: self.identity.paired_count(),
            video_frames_sent: self.video_frames_sent.load(Ordering::Relaxed),
            audio_frames_sent: self.audio_frames_sent.load(Ordering::Relaxed),
            input_events_received: self.input_events_received.load(Ordering::Relaxed),
            last_error: self.last_error.lock().unwrap().clone(),
        }
    }
}

fn bind_companion_with_fallback(preferred: u16) -> Result<(std::net::TcpListener, u16)> {
    if let Ok(listener) = bind_tcp_reusable(preferred) {
        return Ok((listener, preferred));
    }
    // Skip 48012 (Android FileReceiveService) and probe adjacent ports.
    for offset in 1u16..=20 {
        let Some(candidate) = preferred.checked_add(offset) else {
            break;
        };
        if candidate == 48012 {
            continue;
        }
        if let Ok(listener) = bind_tcp_reusable(candidate) {
            return Ok((listener, candidate));
        }
    }
    let listener = bind_tcp_reusable(0)?;
    let actual = listener.local_addr()?.port();
    Ok((listener, actual))
}

/// Owned Android Host runtime instance (also managed via the global singleton API).
pub struct AndroidHostRuntime {
    state: Arc<HostState>,
    workers: Vec<JoinHandle<()>>,
}

impl AndroidHostRuntime {
    pub fn start(config: HostConfig) -> Result<Self> {
        ensure!(
            config.base_port > 5 && config.base_port <= u16::MAX - 22,
            "invalid base_port: {}",
            config.base_port
        );
        let identity = HostIdentity::open_or_create(&config.data_dir)?;
        let http_port = config.base_port;
        let https_port = http_port - 5;
        let preferred_companion_port = if http_port == 48989 || http_port == 47989 {
            DEFAULT_COMPANION_PORT
        } else {
            http_port + 22
        };

        // Bind Companion listener, automatically falling back to an adjacent free port
        // if preferred_companion_port (e.g. 48011) is held by a local client P2P tunnel.
        let (companion_listener, companion_port) = bind_companion_with_fallback(preferred_companion_port)?;
        let (rtsp_manager, rtsp_sockets) = RtspStreamManager::bind(http_port)?;

        let screen_w = config.screen_width.max(64);
        let screen_h = config.screen_height.max(64);
        let refresh_hz = config.refresh_hz.max(1);

        let state = Arc::new(HostState {
            config,
            identity,
            companion_port,
            stop: AtomicBool::new(false),
            text_focus: AtomicBool::new(false),
            hevc_supported: AtomicBool::new(true),
            screen: RwLock::new((screen_w, screen_h, refresh_hz)),
            events: Mutex::new(VecDeque::new()),
            clipboard: Mutex::new((String::new(), 0)),
            video_frames_sent: AtomicU64::new(0),
            audio_frames_sent: AtomicU64::new(0),
            input_events_received: AtomicU64::new(0),
            last_error: Mutex::new(None),
            pin_gate: PinGate::default(),
            approval_gate: ApprovalGate::default(),
            rtsp_manager: Arc::clone(&rtsp_manager),
        });

        let mut workers = Vec::with_capacity(7);
        workers.extend(http_server::spawn_http_servers(
            http_port,
            https_port,
            Arc::clone(&state),
        )?);
        workers.extend(rtsp_manager.spawn_workers(rtsp_sockets, Arc::clone(&state))?);
        workers.push(companion::spawn_companion_server(
            companion_listener,
            Arc::clone(&state),
        )?);

        Ok(Self { state, workers })
    }

    pub fn status(&self) -> HostStatus {
        let running = !self.state.stop.load(Ordering::Acquire);
        self.state.snapshot_status(running)
    }

    pub fn stop(&mut self) -> HostStatus {
        self.state.stop.store(true, Ordering::Release);
        self.state.pin_gate.cancel();
        self.state.approval_gate.cancel();
        self.state.rtsp_manager.cancel_session();
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
        self.state.snapshot_status(false)
    }

    pub fn submit_pin(&self, pin: &str) -> Result<()> {
        self.state.pin_gate.submit(pin)
    }

    pub fn cancel_pin(&self) {
        self.state.pin_gate.cancel();
    }

    pub fn decide_approval(&self, allow: bool) -> Result<()> {
        self.state.approval_gate.decide(allow)
    }

    pub fn list_peers(&self) -> Value {
        self.state.identity.list_peers()
    }

    pub fn remove_peer(&self, uuid: &str) -> Result<bool> {
        self.state.identity.remove_peer(uuid)
    }

    pub fn update_screen(&self, width: u32, height: u32, refresh_hz: u32) {
        if width >= 64 && height >= 64 && refresh_hz >= 1 {
            *self.state.screen.write().unwrap() = (width, height, refresh_hz);
        }
    }

    pub fn push_video_access_unit(&self, data: &[u8], is_keyframe: bool, pts_us: u64) -> bool {
        self.state
            .rtsp_manager
            .push_video_access_unit(data, is_keyframe, pts_us, &self.state)
    }

    pub fn push_audio_opus(&self, data: &[u8]) -> bool {
        self.state.rtsp_manager.push_audio_opus(data, &self.state)
    }

    pub fn poll_events(&self, max: usize) -> Vec<HostEvent> {
        let mut q = self.state.events.lock().unwrap();
        let take = max.min(q.len());
        q.drain(..take).collect()
    }

    pub fn set_clipboard(&self, text: String) {
        let mut clip = self.state.clipboard.lock().unwrap();
        clip.0 = text;
        clip.1 = clip.1.wrapping_add(1);
    }

    pub fn set_text_focus(&self, active: bool) {
        self.state.text_focus.store(active, Ordering::Release);
    }

    pub fn set_hevc_supported(&self, supported: bool) {
        self.state.hevc_supported.store(supported, Ordering::Release);
    }

    pub fn rotate_access_password(&self) -> Result<String> {
        self.state.identity.rotate_access_password()
    }

    pub fn state(&self) -> &Arc<HostState> {
        &self.state
    }
}

impl Drop for AndroidHostRuntime {
    fn drop(&mut self) {
        self.stop();
    }
}

fn detect_local_ip() -> String {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|sock| {
            sock.connect("8.8.8.8:80")?;
            sock.local_addr()
        })
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".to_owned())
}

// ---------------------------------------------------------------------------
// Global singleton API for `android-core` JNI wrappers
// ---------------------------------------------------------------------------

static GLOBAL_RUNTIME: OnceLock<Mutex<Option<AndroidHostRuntime>>> = OnceLock::new();

fn global_slot() -> &'static Mutex<Option<AndroidHostRuntime>> {
    GLOBAL_RUNTIME.get_or_init(|| Mutex::new(None))
}

fn clone_global_state() -> Option<Arc<HostState>> {
    let slot = global_slot().lock().unwrap();
    slot.as_ref().map(|rt| Arc::clone(rt.state()))
}

pub fn start_host(config: HostConfig) -> Result<HostStatus> {
    let existing = {
        let mut slot = global_slot().lock().unwrap();
        slot.take()
    };
    if let Some(mut old) = existing {
        old.stop();
    }
    let runtime = AndroidHostRuntime::start(config)?;
    let status = runtime.status();
    let mut slot = global_slot().lock().unwrap();
    if let Some(mut raced) = slot.replace(runtime) {
        drop(slot);
        raced.stop();
    }
    Ok(status)
}

pub fn stop_host() -> Result<HostStatus> {
    let existing = {
        let mut slot = global_slot().lock().unwrap();
        slot.take()
    };
    if let Some(mut runtime) = existing {
        Ok(runtime.stop())
    } else {
        Ok(HostStatus::default())
    }
}

pub fn host_status() -> HostStatus {
    match clone_global_state() {
        Some(state) => {
            let running = !state.stop.load(Ordering::Acquire);
            state.snapshot_status(running)
        }
        None => HostStatus::default(),
    }
}

pub fn submit_pin(pin: &str) -> Result<()> {
    let Some(state) = clone_global_state() else {
        bail!("Android Host is not running");
    };
    state.pin_gate.submit(pin)
}

pub fn cancel_pin() -> Result<()> {
    let Some(state) = clone_global_state() else {
        bail!("Android Host is not running");
    };
    state.pin_gate.cancel();
    Ok(())
}

pub fn decide_approval(allow: bool) -> Result<()> {
    let Some(state) = clone_global_state() else {
        bail!("Android Host is not running");
    };
    state.approval_gate.decide(allow)
}

pub fn list_peers() -> Value {
    match clone_global_state() {
        Some(state) => state.identity.list_peers(),
        None => json!({ "status": false, "named_certs": [] }),
    }
}

pub fn remove_peer(uuid: &str) -> Result<bool> {
    let Some(state) = clone_global_state() else {
        bail!("Android Host is not running");
    };
    state.identity.remove_peer(uuid)
}

pub fn update_screen(width: u32, height: u32, refresh_hz: u32) {
    if width >= 64 && height >= 64 && refresh_hz >= 1 {
        if let Some(state) = clone_global_state() {
            *state.screen.write().unwrap() = (width, height, refresh_hz);
        }
    }
}

pub fn push_video_access_unit(data: &[u8], is_keyframe: bool, pts_us: u64) -> bool {
    let Some(state) = clone_global_state() else {
        return false;
    };
    state
        .rtsp_manager
        .push_video_access_unit(data, is_keyframe, pts_us, &state)
}

pub fn push_audio_opus(data: &[u8]) -> bool {
    let Some(state) = clone_global_state() else {
        return false;
    };
    state.rtsp_manager.push_audio_opus(data, &state)
}

pub fn poll_events(max: usize) -> Vec<HostEvent> {
    let Some(state) = clone_global_state() else {
        return Vec::new();
    };
    let mut q = state.events.lock().unwrap();
    let take = max.min(q.len());
    q.drain(..take).collect()
}

pub fn set_clipboard(text: String) {
    if let Some(state) = clone_global_state() {
        let mut clip = state.clipboard.lock().unwrap();
        clip.0 = text;
        clip.1 = clip.1.wrapping_add(1);
    }
}

pub fn set_text_focus(active: bool) {
    if let Some(state) = clone_global_state() {
        state.text_focus.store(active, Ordering::Release);
    }
}

pub fn set_hevc_supported(supported: bool) {
    if let Some(state) = clone_global_state() {
        state.hevc_supported.store(supported, Ordering::Release);
    }
}

pub fn rotate_access_password() -> Result<String> {
    let Some(state) = clone_global_state() else {
        bail!("Android Host is not running");
    };
    state.identity.rotate_access_password()
}
