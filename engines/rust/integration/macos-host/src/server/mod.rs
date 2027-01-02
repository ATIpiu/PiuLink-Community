use crate::{
    applications::{Application, Catalog},
    clipboard,
    codec_support::CodecSupport,
    device_access::{
        read_frame, write_frame, Approval, Authority, ChallengeResponse, Channel, ChannelRoute,
        Decision, Outcome, Proof, Reply, INVITATION_LIFETIME,
    },
    display_modes::{self, DisplayKind},
    displays::{self, Inventory, SessionAction},
    enrollment_transport::{self, AUTHENTICATE, DISCOVER, TLS_HANDSHAKE},
    Query,
    identity::{self, Identity},
    input::Input,
    listener::HostAddress,
    microphone, network, paired_clients,
    peer_limit::PeerLimiter,
    session::{DisplaySwitchError, LaunchApplication, Preparation, SessionDisplay, Sessions},
    transfer::{self, Receiver, SendEndpoint, SendTarget, TransferIdentity},
    virtual_displays::VirtualDisplays,
};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use fs2::FileExt;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    env,
    ffi::{c_char, c_void, CString},
    fs,
    io::{self, BufRead, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering},
        mpsc, Arc, Mutex, MutexGuard,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
use zeroize::Zeroizing;


#[path = "../transfer_peers.rs"]
mod transfer_peers;
use transfer_peers::{PairRequest, TransferPeers};

mod advertisement;
mod commands;
mod companion;
mod config;
mod session_displays;
mod files;
mod http;
mod pairing;
mod types;

#[cfg(test)]
mod tests;

pub(crate) use config::RequiredListener;

#[allow(unused_imports)]
use advertisement::*;
#[allow(unused_imports)]
use commands::*;
#[allow(unused_imports)]
use companion::*;
#[allow(unused_imports)]
use config::*;
#[allow(unused_imports)]
use files::*;
#[allow(unused_imports)]
use http::*;
#[allow(unused_imports)]
use pairing::*;
#[allow(unused_imports)]
use types::*;

pub(super) const HELP: &str =
    "Usage: PiuLinkHost --profile DIR --capture HELPER [--bind IP] [--port PORT] [--managed-ports] [--name NAME] [--display-id ID] [--clipboard true|false] [--session-guardian-default true|false] [--file-inbox DIR] [--microphone-device UID|auto] [--microphone-default-input true|false] [--virtual-displays true|false] [--super-screen-isolate true|false] [--headless-capture]";
pub(super) const GUARDIAN_POLL: Duration = Duration::from_millis(250);
pub(super) const DESKTOP_ART: &[u8] = include_bytes!("../../../../host/assets/desktop.png");
pub(super) const MAX_CLIENTS: usize = 48;
// One peer may not hold more than a sixth of the shared connection slots.
pub(super) const MAX_CLIENTS_PER_PEER: usize = 8;
pub(super) const MAX_ACCESS_CLIENTS: usize = 8;
pub(super) const REQUEST_LIMIT: usize = 24 * 1024;
pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
pub(super) const COMPANION_OFFSET: u16 = 22;
pub(super) const DEFAULT_GAMESTREAM_PORT: u16 = 48989;
pub(super) const LEGACY_GAMESTREAM_PORT: u16 = 47989;
pub(super) const COMPANION_PORT: u16 = 48011;
pub(super) const TRANSFER_OFFSET: u16 = 23;
pub(super) const RTSP_OFFSET: u16 = 21;
pub(super) const MAX_FILE_SENDS: usize = 4;
pub(super) const MAX_FILE_TUNNELS: usize = 4;
pub(super) const PRIVATE_COMPANION_PORT: u16 = 48013;
pub(super) const COMPANION_HEADER_LIMIT: usize = 8192;
pub(super) const COMPANION_BODY_LIMIT: usize = 4096;
pub(super) const INPUT_STATUS_PATH: &str = "/v1/displays/input-status";
pub(super) const INPUT_STATUS_BODY_LIMIT: usize = 512;
pub(super) const MICROPHONE_PATH: &str = "/v1/microphone";
pub(super) const MICROPHONE_UPGRADE: &str = "piulink-microphone-v1";
pub(super) const MICROPHONE_POLL: Duration = Duration::from_millis(200);
pub(super) const MICROPHONE_USE_TTL: Duration = Duration::from_secs(1);
pub(super) const DISPLAY_LEASE_LIFETIME: Duration = Duration::from_secs(45);
pub(super) const BULK_UNPAIR_MARKER: &str = "unpair-all.pending";
pub(super) const BULK_UNPAIR_PENDING: &str = "bulk_revocation_pending";
pub(super) static INPUT_ACCESS_PROMPT: AtomicBool = AtomicBool::new(false);


pub(super) struct ShutdownGuard<'a>(&'a Arc<Host>);

impl Drop for ShutdownGuard<'_> {
    fn drop(&mut self) {
        self.0.stopped.store(true, Ordering::Release);
        if let Some(files) = self.0.files.as_ref() {
            if let Ok(jobs) = files.jobs.lock() {
                for job in jobs.values() {
                    job.store(true, Ordering::Release);
                }
            }
        }
        self.0.sessions.shutdown();
        let file_tunnels = {
            let mut access = self.0.access.lock().unwrap_or_else(|e| e.into_inner());
            access.stop_file_tunnels();
            std::mem::take(&mut access.file_tunnels)
        };
        drop(file_tunnels);
        self.0
            .virtual_displays
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        // Wait briefly for in-flight HTTP/microphone/folder-send threads to unwind their Drop guards
        // (restoring routed default microphone input and removing $TMPDIR folder archives).
        let drain_deadline = Instant::now() + Duration::from_millis(1800);
        while Instant::now() < drain_deadline {
            let conns = self.0.connections.load(Ordering::Acquire);
            let mic_busy = self
                .0
                .microphone
                .get()
                .is_some_and(|mic| mic.claimed.load(Ordering::Acquire));
            let jobs_busy = self
                .0
                .files
                .as_ref()
                .and_then(|files| files.jobs.lock().ok().map(|jobs| !jobs.is_empty()))
                .unwrap_or(false);
            if conns == 0 && !mic_busy && !jobs_busy {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

pub(crate) fn run() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args == ["--help"] {
        println!("{HELP}");
        return Ok(());
    }
    if args == ["--version"] {
        println!("PiuLinkHost {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args == ["--input-access"] || args == ["--input-access-request"] {
        let allowed = if args == ["--input-access-request"] {
            crate::input::Input::request_access()
        } else {
            crate::input::Input::has_access()
        };
        println!("{allowed}");
        return Ok(());
    }
    if args == ["--gamepad-status"] {
        println!(
            "{}",
            json!({"authorized": crate::gamepad_native::authorized()})
        );
        return Ok(());
    }
    let options = Options::parse(args)?;
    if options.headless_capture {
        ensure!(
            Inventory::read(&options.capture)?.is_fixture(crate::session::HEADLESS_DISPLAY),
            "Headless capture requires the matching generated display helper"
        );
    }
    let http = RequiredListener::GameStreamHttp.listen(options.bind, options.port)?;
    let https = RequiredListener::GameStreamTls.listen(options.bind, options.port - 5)?;
    let companion = RequiredListener::Companion.listen(options.bind, options.companion_port)?;
    for listener in [&http, &https, &companion] {
        listener.set_nonblocking(true)?;
    }
    let identity = prepare_profile(&options.profile)?;
    let authority = Authority::open(
        &options.profile,
        &enrollment_transport::host_spki(&identity)?,
    )?;
    recover_bulk_unpair(&options.profile, &identity, &authority)
        .context("Resume interrupted device revocation")?;
    let codecs = probe_codecs(&options.capture);
    let clipboard = options
        .clipboard
        .then(|| clipboard::helper(&options.capture))
        .flatten();
    let microphone_helper = options.capture.with_file_name("PiuLinkMicrophone");
    let route_journal = options.profile.canonicalize()?.join(microphone::ROUTE_JOURNAL);
    if !options.headless_capture
        && route_journal.exists()
        && microphone::recover_default_input(&microphone_helper, &route_journal).is_err()
    {
        eprintln!("Default microphone restoration is pending.");
    }
    // Only the managed app opts into retrying a missing driver. An explicit UID
    // must never fall back to another device, nor may a headless host auto-route.
    let microphone_auto = (!options.headless_capture && options.microphone_device.as_deref() == Some("auto"))
        .then(|| (microphone_helper.clone(), options.microphone_default_input.then(|| route_journal.clone())));
    let microphone = options
        .microphone_device
        .as_deref()
        .filter(|uid| *uid != "auto")
        .and_then(|uid| match microphone::device(&microphone_helper, uid) {
            Ok(Some(name)) => Some(RemoteMicrophone {
                helper: microphone_helper,
                uid: uid.to_owned(),
                name,
                default_input_route: options.microphone_default_input.then_some(route_journal),
                claimed: AtomicBool::new(false),
                active: AtomicBool::new(false),
                use_probe: Mutex::new(None),
            }),
            _ => {
                eprintln!("Remote microphone device is unavailable.");
                None
            }
        });
    let files =
        options.file_inbox.zip(options.file_port).and_then(
            |(inbox, port)| match FileTransfers::open(&options.profile, port, inbox) {
                Ok(files) => Some(files),
                Err(_) => {
                    eprintln!("File transfer registry or identity is unavailable.");
                    None
                }
            },
        );
    let virtual_displays = Arc::new(Mutex::new(VirtualDisplays::new(
        &options.capture,
        options.virtual_displays,
    )));
    let guardian_path = options.profile.join("session-guardian.json");
    let guardian_enabled = match fs::read(&guardian_path) {
        Ok(value) => serde_json::from_slice(&value).unwrap_or(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => options.session_guardian_default,
        Err(_) => false,
    };
    let super_screen_isolate_path = options.profile.join("super-screen-isolate.json");
    let super_screen_isolate_enabled = match fs::read(&super_screen_isolate_path) {
        Ok(value) => serde_json::from_slice(&value)
            .unwrap_or_else(|_| options.super_screen_isolate.unwrap_or(false)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            options.super_screen_isolate.unwrap_or(false)
        }
        Err(_) => options.super_screen_isolate.unwrap_or(false),
    };
    let host = Arc::new(Host {
        enrollment_tls: enrollment_transport::tls(&identity)?,
        identity,
        catalog: Catalog::new(&options.profile),
        authority,
        access: Mutex::new(AccessState::default()),
        sessions: (if options.headless_capture {
            Sessions::headless(options.capture, options.port, codecs)
        } else {
            Sessions::new(options.capture, options.port, codecs, options.display)
        })
        .with_virtual_displays(virtual_displays.clone()),
        guardian_path,
        super_screen_isolate_path,
        clipboard,
        microphone: microphone.map(std::sync::OnceLock::from).unwrap_or_default(),
        microphone_auto,
        virtual_displays,
        files,
        name: options.name,
        bind: options.bind,
        port: options.port,
        companion_port: options.companion_port,
        connections: AtomicUsize::new(0),
        peers: PeerLimiter::new(MAX_CLIENTS_PER_PEER),
        access_connections: AtomicUsize::new(0),
        local_display_switch: AtomicBool::new(false),
        remote_scale_percent: AtomicU16::new(0),
        revocation_pending: AtomicBool::new(false),
        stopped: AtomicBool::new(false),
    });
    host.sessions.set_guardian(guardian_enabled);
    host.sessions
        .set_super_screen_isolate(super_screen_isolate_enabled);
    let receiver = host
        .files
        .as_ref()
        .and_then(|files| match host.start_file_receiver(files) {
            Ok(receiver) => {
                files.ready.store(true, Ordering::Release);
                Some(receiver)
            }
            Err(_) => {
                eprintln!("File transfer listener is unavailable.");
                None
            }
        });
    let mut discovery = advertise(options.bind, &host.name, host.port);
    let diagnostics = DiagnosticsReadiness {
        host_id: Uuid::parse_str(&host.identity.id)
            .ok()
            .filter(|id| !id.is_nil()),
        http: http.local_addr()?.port(),
        https: https.local_addr()?.port(),
        companion: companion.local_addr()?.port(),
        file_transfer: receiver
            .as_ref()
            .map(|receiver| receiver.local_addr().port()),
        discovery: discovery.is_some(),
    };
    if let Some(id) = diagnostics.host_id {
        println!("Host identity {id}");
    }
    println!("Host ready: {}", options.bind.with_port(options.port));
    install_termination_signals();
    let _shutdown_guard = ShutdownGuard(&host);
    let _main_runloop_guard = crate::input::MainRunLoopGuard::activate();
    let command_host = host.clone();
    thread::spawn(move || command_host.commands(diagnostics));
    let mut next_guardian_poll = Instant::now();
    let mut had_active_session = false;
    let mut next_bonjour_check = Instant::now() + Duration::from_secs(5);
    while !host.stopped.load(Ordering::Acquire) && !SIGNAL_STOP.load(Ordering::Acquire) {
        for (listener, protocol) in [
            (&http, Protocol::Http),
            (&https, Protocol::GameStreamTls),
            (&companion, Protocol::Companion),
        ] {
            match listener.accept() {
                Ok((stream, _)) => host.accept(stream, protocol),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::InvalidInput
                    ) || matches!(
                        error.raw_os_error(),
                        Some(libc::EMFILE)
                            | Some(libc::ENFILE)
                            | Some(libc::EINVAL)
                            | Some(libc::EPROTO)
                            | Some(libc::ENOBUFS)
                            | Some(libc::ENOMEM)
                    ) => {}
                Err(error) => return Err(error.into()),
            }
        }
        host.accept_tunnel()?;
        host.reap_file_tunnels();
        let now = Instant::now();
        if now >= next_guardian_poll {
            let active_now = host.sessions.current_application().is_some();
            if had_active_session && !active_now {
                host.remote_scale_percent.store(0, Ordering::Release);
                println!("Client session ended");
            }
            had_active_session = active_now;
            if let Some(id) = host.sessions.poll_guardian(now) {
                host.remote_scale_percent.store(0, Ordering::Release);
                println!("Session guardian released {id}");
            }
            next_guardian_poll = now + GUARDIAN_POLL;
        }
        if options.bind.ip().is_unspecified() && now >= next_bonjour_check {
            if !discovery.as_ref().is_some_and(Advertisement::poll_healthy) {
                drop(discovery.take());
                discovery = advertise(options.bind, &host.name, host.port);
            }
            next_bonjour_check = now + Duration::from_secs(5);
        }
        if !crate::input::pump_main_runloop(Duration::from_millis(10)) {
            thread::sleep(Duration::from_millis(10));
        }
    }
    Ok(())
}

pub(super) struct Host {
    pub(super) identity: Identity,
    pub(super) catalog: Catalog,
    pub(super) enrollment_tls: Arc<ServerConfig>,
    pub(super) authority: Authority,
    pub(super) access: Mutex<AccessState>,
    pub(super) sessions: Sessions,
    pub(super) guardian_path: PathBuf,
    pub(super) super_screen_isolate_path: PathBuf,
    pub(super) clipboard: Option<PathBuf>,
    pub(super) microphone: std::sync::OnceLock<RemoteMicrophone>,
    pub(super) microphone_auto: Option<(PathBuf, Option<PathBuf>)>,
    pub(super) virtual_displays: Arc<Mutex<VirtualDisplays>>,
    pub(super) files: Option<FileTransfers>,
    pub(super) name: String,
    pub(super) bind: HostAddress,
    pub(super) port: u16,
    pub(super) companion_port: u16,
    pub(super) connections: AtomicUsize,
    pub(super) peers: PeerLimiter,
    pub(super) access_connections: AtomicUsize,
    pub(super) local_display_switch: AtomicBool,
    pub(super) remote_scale_percent: AtomicU16,
    pub(super) revocation_pending: AtomicBool,
    pub(super) stopped: AtomicBool,
}

pub(super) struct Connection(Arc<Host>);
impl Drop for Connection {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, Ordering::Release);
    }
}

impl Host {
    // Retry after driver installation. All racing requests share a single device
    // claim, and an empty helper inventory never poisons future attempts.
    fn ready_microphone(&self) -> Option<&RemoteMicrophone> {
        if let Some(device) = self.microphone.get() {
            return Some(device);
        }
        let (helper, route) = self.microphone_auto.as_ref()?;
        let (uid, name) = microphone::preferred_virtual_device(helper).ok()??;
        Some(self.microphone.get_or_init(|| RemoteMicrophone {
            helper: helper.clone(),
            uid,
            name,
            default_input_route: route.clone(),
            claimed: AtomicBool::new(false),
            active: AtomicBool::new(false),
            use_probe: Mutex::new(None),
        }))
    }
}
