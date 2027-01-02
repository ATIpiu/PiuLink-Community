pub mod assist_p2p;
pub mod c_abi;
pub mod forward;
pub mod ice;
pub mod mobile_compat;
pub mod nat_probe;
pub mod net_iface;
pub mod punch;
pub mod qos_probe;
pub mod quic;
pub mod raw;
pub mod direct_punch;
pub mod signal_v3;
pub mod stun;
pub mod tcp_relay;
pub mod transport;
pub mod updates;
pub mod upnp;

#[cfg(target_os = "android")]
pub mod android_jni;

#[cfg(test)]
pub mod sim_nat;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io,
    net::{IpAddr, SocketAddr},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use time::OffsetDateTime;
use tokio::sync::{mpsc as asynchronous, oneshot};
use webrtc_util::Conn;
use zeroize::{Zeroize, Zeroizing};

pub const FILE_TRANSFER_PORT: u16 = 48012;
pub const DESKTOP_FILE_RECEIVE_PORT: u16 = 48013;
const COMPANION_PORT: u16 = 48011;
pub const DEFAULT_TCP_PORTS: [u16; 4] = [48984, 48989, 49010, 48011];
pub const DEFAULT_UDP_PORTS: [u16; 4] = [48998, 48999, 49000, 49010];

const QUIC_QUEUE: usize = 2048;
const MEDIA_IN_QUEUE: usize = 2048;
const PRIORITY_OUT_QUEUE: usize = 256;
// 2K/4K keyframes + 20% FEC can burst 300-600 shards; 2048 absorbs bursts on
// both TX and RX without silent drops on the single-threaded tunnel runtime.
const VIDEO_OUT_QUEUE: usize = 2048;
const QUIC_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(8);
const QUIC_AUTH_TIMEOUT: Duration = Duration::from_secs(8);
const POST_PATH_STARTUP_BUDGET: Duration = Duration::from_secs(18);

pub type SocketBinder = dyn Fn(i32) -> io::Result<()> + Send + Sync;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Source,
    Host,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Source => "source",
            Role::Host => "host",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lease {
    #[serde(default)]
    pub service_base: String,
    pub lease_id: String,
    pub ticket: String,
    pub transport_key: String,
    pub source_client_id: String,
    pub host_client_id: String,
    #[serde(default, with = "optional_rfc3339")]
    pub expires_at: Option<OffsetDateTime>,
}

impl std::fmt::Debug for Lease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lease")
            .field("service_base", &self.service_base)
            .field("lease_id", &self.lease_id)
            .field("ticket", &"[redacted]")
            .field("transport_key", &"[redacted]")
            .field("source_client_id", &self.source_client_id)
            .field("host_client_id", &self.host_client_id)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.ticket.zeroize();
        self.transport_key.zeroize();
    }
}

mod optional_rfc3339 {
    use serde::{self, Deserialize, Deserializer, Serializer};
    use time::{format_description::well_known::Rfc3339, OffsetDateTime};

    pub fn serialize<S>(value: &Option<OffsetDateTime>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match value {
            Some(dt) => {
                let s = dt.format(&Rfc3339).map_err(serde::ser::Error::custom)?;
                serializer.serialize_some(&s)
            }
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<OffsetDateTime>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let opt = Option::<String>::deserialize(deserializer)?;
        match opt {
            None => Ok(None),
            Some(ref s) if s.is_empty() || s.starts_with("0001-01-01") => Ok(None),
            Some(s) => OffsetDateTime::parse(&s, &Rfc3339)
                .map(Some)
                .map_err(serde::de::Error::custom),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Stats {
    #[serde(rename = "TCPStreams")]
    pub tcp_streams: u64,
    #[serde(rename = "UDPPacketsSent")]
    pub udp_packets_sent: u64,
    #[serde(rename = "UDPPacketsRecv")]
    pub udp_packets_recv: u64,
    #[serde(rename = "UDPBytesSent")]
    pub udp_bytes_sent: u64,
    #[serde(rename = "UDPBytesRecv")]
    pub udp_bytes_recv: u64,
    #[serde(rename = "DroppedDatagrams")]
    pub dropped_datagrams: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TransportPreference {
    /// Try direct UDP P2P first; fall back to outer TCP relay when configured.
    #[default]
    Auto,
    /// Force direct UDP P2P only.
    Udp,
    /// Force outer TCP anti-QoS relay transport (zero public UDP media traffic).
    TcpRelay,
}

pub fn parse_transport_preference(raw: &str) -> Option<TransportPreference> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Some(TransportPreference::Auto),
        "udp" => Some(TransportPreference::Udp),
        "tcp-relay" | "tcprelay" | "tcp_relay" => Some(TransportPreference::TcpRelay),
        _ => None,
    }
}

pub fn env_tcp_relay_addr() -> Option<String> {
    std::env::var("PIULINK_TCP_RELAY_ADDR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn env_transport_preference() -> Option<TransportPreference> {
    std::env::var("PIULINK_TRANSPORT_MODE")
        .ok()
        .and_then(|s| parse_transport_preference(&s))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputConfig {
    pub lease: Lease,
    pub client_id: String,
    pub role: Role,
    #[serde(default)]
    pub listen_host: String,
    #[serde(default)]
    pub forward_host: String,
    #[serde(default)]
    pub private_companion: bool,
    #[serde(default)]
    pub private_file_transfer_port: u16,
    #[serde(default)]
    pub ephemeral_file_port: bool,
    #[serde(default)]
    pub reverse_file_target_port: u16,
    #[serde(default)]
    pub tcp_ports: Vec<u16>,
    #[serde(default)]
    pub udp_ports: Vec<u16>,
    #[serde(default)]
    pub reverse_file_transfer: bool,
    #[serde(default)]
    pub allow_ephemeral_port_fallback: bool,
    #[serde(default)]
    pub default_gateway_v4: Option<String>,
    #[serde(default)]
    pub transport_mode: TransportPreference,
    #[serde(default)]
    pub tcp_relay_addr: Option<String>,
}

#[derive(Clone)]
pub struct Config {
    pub lease: Lease,
    pub client_id: String,
    pub role: Role,
    pub listen_host: String,
    pub forward_host: String,
    pub private_companion: bool,
    pub private_file_transfer_port: u16,
    pub ephemeral_file_port: bool,
    pub reverse_file_transfer: bool,
    pub reverse_file_target_port: u16,
    pub tcp_ports: Vec<u16>,
    pub udp_ports: Vec<u16>,
    pub default_gateway_v4: Option<std::net::Ipv4Addr>,
    pub transport_mode: TransportPreference,
    pub tcp_relay_addr: Option<String>,
    pub startup_timeout: Duration,
    pub idle_timeout: Duration,
    pub allow_ephemeral_port_fallback: bool,
    pub allow_loopback_test: bool,
}

impl Config {
    pub fn from_input(input: InputConfig, ephemeral_file_port: bool, reverse_target: u16) -> Self {
        let default_gateway_v4 = input
            .default_gateway_v4
            .as_deref()
            .and_then(|s| s.trim().parse::<std::net::Ipv4Addr>().ok())
            .filter(|ip| !ip.is_unspecified() && !ip.is_loopback());
        Self {
            lease: input.lease,
            client_id: input.client_id,
            role: input.role,
            listen_host: input.listen_host,
            forward_host: input.forward_host,
            private_companion: input.private_companion,
            private_file_transfer_port: input.private_file_transfer_port,
            ephemeral_file_port: ephemeral_file_port || input.ephemeral_file_port,
            reverse_file_transfer: input.reverse_file_transfer,
            reverse_file_target_port: if reverse_target == 0 {
                input.reverse_file_target_port
            } else {
                reverse_target
            },
            tcp_ports: input.tcp_ports,
            udp_ports: input.udp_ports,
            default_gateway_v4,
            transport_mode: if input.transport_mode == TransportPreference::Auto {
                env_transport_preference().unwrap_or(TransportPreference::Auto)
            } else {
                input.transport_mode
            },
            tcp_relay_addr: input
                .tcp_relay_addr
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(env_tcp_relay_addr),
            startup_timeout: Duration::ZERO,
            idle_timeout: Duration::ZERO,
            // Harmony's native streaming transport uses the virtual ports.
            // Retry a fresh loopback IP as one set on conflict. The separate
            // file receiver can still use its explicit ephemeral mapping.
            allow_ephemeral_port_fallback: input.allow_ephemeral_port_fallback
                && !cfg!(target_env = "ohos"),
            allow_loopback_test: false,
        }
    }

    pub fn normalize(
        &mut self,
        bound_bearer: bool,
    ) -> Result<(String, Zeroizing<[u8; 32]>), String> {
        if self.listen_host.is_empty() {
            self.listen_host = "127.0.0.1".into();
        }
        if self.forward_host.is_empty() {
            self.forward_host = "127.0.0.1".into();
        }
        if self.tcp_ports.is_empty() {
            self.tcp_ports.extend_from_slice(&DEFAULT_TCP_PORTS);
            if self.role == Role::Host || self.ephemeral_file_port {
                self.tcp_ports.push(FILE_TRANSFER_PORT);
            }
        }
        if self.udp_ports.is_empty() {
            self.udp_ports.extend_from_slice(&DEFAULT_UDP_PORTS);
        }
        self.tcp_relay_addr = self
            .tcp_relay_addr
            .take()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(env_tcp_relay_addr);
        if self.transport_mode == TransportPreference::Auto {
            if let Some(env_mode) = env_transport_preference() {
                self.transport_mode = env_mode;
            }
        }
        if self.startup_timeout.is_zero() {
            self.startup_timeout = if bound_bearer {
                Duration::from_secs(28)
            } else {
                Duration::from_secs(30)
            };
        }
        if self.idle_timeout.is_zero() {
            self.idle_timeout = Duration::from_secs(90);
        }
        if self.reverse_file_target_port != 0
            && (self.role != Role::Source
                || !self.reverse_file_transfer
                || self.reverse_file_target_port != DESKTOP_FILE_RECEIVE_PORT)
        {
            return Err("invalid desktop file receive port".into());
        }
        if self.lease.lease_id.is_empty()
            || self.lease.ticket.is_empty()
            || self.client_id.is_empty()
        {
            return Err("lease ID, ticket, and client ID are required".into());
        }
        // Allow up to 24h local clock-skew tolerance so a misconfigured client/host
        // timezone or drifted RTC does not abort startup before the rendezvous server
        // validates ticket expiry authoritatively.
        if let Some(exp) = self.lease.expires_at {
            if exp + time::Duration::hours(24) <= OffsetDateTime::now_utc() {
                return Err("connection lease has expired".into());
            }
        }
        let expected_id = match self.role {
            Role::Source => &self.lease.source_client_id,
            Role::Host => &self.lease.host_client_id,
        };
        if &self.client_id != expected_id {
            return Err("client ID does not match the lease role".into());
        }
        let raw_key = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(&self.lease.transport_key)
                .map_err(|_| "transport key must be a 32-byte base64url value".to_string())?,
        );
        if raw_key.len() != 32 {
            return Err("transport key must be a 32-byte base64url value".into());
        }
        let mut secret = Zeroizing::new([0u8; 32]);
        secret.copy_from_slice(&raw_key);
        self.lease.transport_key.zeroize();

        let listen_ip: IpAddr = self
            .listen_host
            .parse()
            .map_err(|_| "endpoint adapters must bind to loopback".to_string())?;
        let forward_ip: IpAddr = self
            .forward_host
            .parse()
            .map_err(|_| "endpoint adapters must bind to loopback".to_string())?;
        if !listen_ip.is_loopback() || !forward_ip.is_loopback() {
            return Err("endpoint adapters must bind to loopback".into());
        }
        validate_ports(&self.tcp_ports).map_err(|e| format!("TCP ports: {e}"))?;
        validate_ports(&self.udp_ports).map_err(|e| format!("UDP ports: {e}"))?;
        if self.ephemeral_file_port
            && (self.role != Role::Source || !self.tcp_ports.contains(&FILE_TRANSFER_PORT))
        {
            return Err(
                "ephemeral file forwarding requires virtual TCP port 48012 on the source".into(),
            );
        }
        if (self.private_companion || self.private_file_transfer_port != 0)
            && (self.role != Role::Host || forward_ip != IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
        {
            return Err("private forwarding requires the local IPv4 Host".into());
        }
        if self.private_companion
            && (!self.tcp_ports.contains(&COMPANION_PORT)
                || self.tcp_ports.contains(&DESKTOP_FILE_RECEIVE_PORT))
        {
            return Err(
                "private companion forwarding requires virtual TCP port 48011 and excludes 48013"
                    .into(),
            );
        }
        let file_port = self.private_file_transfer_port;
        if file_port != 0
            && (!self.tcp_ports.contains(&FILE_TRANSFER_PORT)
                || file_port < 1024
                || file_port == DESKTOP_FILE_RECEIVE_PORT
                || self.tcp_ports.contains(&file_port)
                || DEFAULT_TCP_PORTS.contains(&file_port))
        {
            return Err("private file forwarding requires virtual TCP port 48012 and a distinct local endpoint".into());
        }
        let base = service_base(&self.lease.service_base, self.allow_loopback_test)?;
        Ok((base, secret))
    }

    fn host_tcp_mappings(&self) -> impl Iterator<Item = (u16, u16)> {
        [
            self.private_companion
                .then_some((COMPANION_PORT, DESKTOP_FILE_RECEIVE_PORT)),
            (self.private_file_transfer_port != 0)
                .then_some((FILE_TRANSFER_PORT, self.private_file_transfer_port)),
        ]
        .into_iter()
        .flatten()
    }

    pub fn peer_client_id(&self) -> &str {
        match self.role {
            Role::Source => &self.lease.host_client_id,
            Role::Host => &self.lease.source_client_id,
        }
    }
}

pub fn service_base(value: &str, allow_http_loopback: bool) -> Result<String, String> {
    if value.is_empty() {
        return Ok(ice::DEFAULT_SERVICE.to_owned());
    }
    if value.contains(['\\', '#', '?']) {
        return Err("invalid HTTPS invitation service".into());
    }
    let uri = ureq::http::Uri::try_from(value)
        .map_err(|_| "invalid HTTPS invitation service".to_string())?;
    if uri.authority().is_some_and(|a| a.as_str().contains('@')) {
        return Err("invalid HTTPS invitation service".into());
    }
    let scheme = uri.scheme_str().unwrap_or("");
    let host = uri.host().unwrap_or("");
    let is_loopback_host = host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    let ok_scheme = scheme == "https" || (allow_http_loopback && scheme == "http" && is_loopback_host);
    // Custom installations can mount rendezvous below a path prefix. Keep
    // concatenated routes unambiguous across HTTP clients and reverse proxies.
    let path = uri.path();
    let clean_prefix = path.len() <= 512
        && path.starts_with('/')
        && path.ends_with('/')
        && value.ends_with('/')
        && (path == "/" || path[1..path.len() - 1].split('/').all(|segment| {
            !segment.is_empty()
                && !matches!(segment, "." | "..")
                && segment.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
        }));
    if !ok_scheme || host.is_empty() || !clean_prefix {
        return Err("invalid HTTPS invitation service".into());
    }
    Ok(value.to_owned())
}

fn validate_ports(ports: &[u16]) -> Result<(), String> {
    let mut seen = HashSet::with_capacity(ports.len());
    for &p in ports {
        if p == 0 {
            return Err("port 0 is not allowed".into());
        }
        if !seen.insert(p) {
            return Err(format!("duplicate port {p}"));
        }
    }
    Ok(())
}

pub struct TunnelSession {
    peer: String,
    listen_host: String,
    file_transfer_port: u16,
    tcp_port_map: HashMap<u16, u16>,
    udp_port_map: HashMap<u16, u16>,
    reverse_file_transfer: bool,
    counters: Arc<raw::Counters>,
    tcp_streams: Arc<AtomicU64>,
    ice_overflow: Arc<AtomicU64>,
    ended: Arc<AtomicBool>,
    err: Arc<Mutex<Option<String>>>,
    stop: Mutex<Option<oneshot::Sender<()>>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

struct ReadyInfo {
    peer: String,
    listen_host: String,
    file_transfer_port: u16,
    tcp_port_map: HashMap<u16, u16>,
    udp_port_map: HashMap<u16, u16>,
    reverse_file_transfer: bool,
    counters: Arc<raw::Counters>,
    tcp_streams: Arc<AtomicU64>,
    ice_overflow: Arc<AtomicU64>,
}

impl TunnelSession {
    pub fn start(cfg: Config, cancelled: Option<&AtomicBool>) -> Result<Self, String> {
        Self::start_inner(cfg, None, cancelled)
    }

    pub fn start_on_network(
        cfg: Config,
        iface: &str,
        binder: Arc<SocketBinder>,
        cancelled: Option<&AtomicBool>,
    ) -> Result<Self, String> {
        if iface.is_empty() {
            return Err("missing direct network".into());
        }
        Self::start_inner(cfg, Some((iface.to_owned(), binder)), cancelled)
    }

    fn start_inner(
        mut cfg: Config,
        bound: Option<(String, Arc<SocketBinder>)>,
        cancelled: Option<&AtomicBool>,
    ) -> Result<Self, String> {
        let (base, secret) = cfg.normalize(bound.is_some())?;
        let startup_timeout = cfg.startup_timeout;
        let (ready_tx, ready_rx) = mpsc::channel::<Result<ReadyInfo, String>>();
        let (stop_tx, stop_rx) = oneshot::channel();
        let ended = Arc::new(AtomicBool::new(false));
        let err_slot = Arc::new(Mutex::new(None));
        let worker_ended = ended.clone();
        let worker_err = err_slot.clone();

        let thread = thread::Builder::new()
            .name("piulink-tunnel".into())
            .spawn(move || {
                run_worker(
                    cfg,
                    base,
                    secret,
                    bound,
                    ready_tx,
                    stop_rx,
                    worker_ended,
                    worker_err,
                );
            })
            .map_err(|e| format!("spawn tunnel worker: {e}"))?;

        let deadline =
            Instant::now() + startup_timeout + POST_PATH_STARTUP_BUDGET + Duration::from_secs(2);
        let info = loop {
            if cancelled.is_some_and(|c| c.load(Ordering::Acquire)) {
                let _ = stop_tx.send(());
                let _ = thread.join();
                return Err("cancelled".into());
            }
            if Instant::now() >= deadline {
                let _ = stop_tx.send(());
                let _ = thread.join();
                return Err("connection startup timed out".into());
            }
            match ready_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(Ok(info)) => break info,
                Ok(Err(err)) => {
                    let _ = thread.join();
                    return Err(err);
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = thread.join();
                    return Err("tunnel worker exited unexpectedly".into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        };

        Ok(Self {
            peer: info.peer,
            listen_host: info.listen_host,
            file_transfer_port: info.file_transfer_port,
            tcp_port_map: info.tcp_port_map,
            udp_port_map: info.udp_port_map,
            reverse_file_transfer: info.reverse_file_transfer,
            counters: info.counters,
            tcp_streams: info.tcp_streams,
            ice_overflow: info.ice_overflow,
            ended,
            err: err_slot,
            stop: Mutex::new(Some(stop_tx)),
            worker: Mutex::new(Some(thread)),
        })
    }

    pub fn peer_address(&self) -> &str {
        &self.peer
    }

    pub fn listen_host(&self) -> &str {
        &self.listen_host
    }

    pub fn file_transfer_local_port(&self) -> u16 {
        if self.alive() {
            self.file_transfer_port
        } else {
            0
        }
    }

    pub fn local_tcp_port(&self, virtual_port: u16) -> u16 {
        self.tcp_port_map
            .get(&virtual_port)
            .copied()
            .unwrap_or(virtual_port)
    }

    pub fn local_udp_port(&self, virtual_port: u16) -> u16 {
        self.udp_port_map
            .get(&virtual_port)
            .copied()
            .unwrap_or(virtual_port)
    }

    pub fn supports_reverse_file_transfer(&self) -> bool {
        self.reverse_file_transfer
    }

    pub fn alive(&self) -> bool {
        !self.ended.load(Ordering::Acquire)
    }

    pub fn stats(&self) -> Stats {
        let mut s = self
            .counters
            .snapshot(self.tcp_streams.load(Ordering::Relaxed));
        s.dropped_datagrams += self.ice_overflow.load(Ordering::Relaxed);
        s
    }

    pub fn stop(&self) {
        if let Ok(mut stop) = self.stop.lock() {
            if let Some(tx) = stop.take() {
                let _ = tx.send(());
            }
        }
        if let Ok(mut worker) = self.worker.lock() {
            if let Some(handle) = worker.take() {
                let _ = handle.join();
            }
        }
    }

    pub fn wait(&self) -> Result<(), String> {
        if let Ok(mut worker) = self.worker.lock() {
            if let Some(handle) = worker.take() {
                let _ = handle.join();
            }
        }
        if let Ok(guard) = self.err.lock() {
            if let Some(e) = guard.clone() {
                return Err(e);
            }
        }
        Ok(())
    }
}

impl Drop for TunnelSession {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_worker(
    cfg: Config,
    base: String,
    secret: Zeroizing<[u8; 32]>,
    bound: Option<(String, Arc<SocketBinder>)>,
    ready_tx: mpsc::Sender<Result<ReadyInfo, String>>,
    mut stop_rx: oneshot::Receiver<()>,
    ended: Arc<AtomicBool>,
    err_slot: Arc<Mutex<Option<String>>>,
) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        let _ = ready_tx.send(Err("create tokio runtime failed".into()));
        ended.store(true, Ordering::Release);
        return;
    };

    runtime.block_on(async move {
        let stopping = Arc::new(AtomicBool::new(false));
        let established = tokio::select! {
            _ = &mut stop_rx => Err("cancelled".into()),
            res = establish(&cfg, &base, &secret, bound.as_ref(), stopping.clone()) => res,
        };
        stopping.store(true, Ordering::Release);

        match established {
            Ok((active, info)) => {
                let _ = ready_tx.send(Ok(info));
                let terminal_err = tokio::select! {
                    _ = &mut stop_rx => None,
                    reason = active.connection.closed() => {
                        match reason {
                            quinn::ConnectionError::LocallyClosed
                            | quinn::ConnectionError::ApplicationClosed(_) => None,
                            other => Some(other.to_string()),
                        }
                    }
                    res = active.from_ice => res.unwrap_or_else(|e| Some(format!("tunnel recv task panicked: {e}"))),
                    res = active.to_ice => res.unwrap_or_else(|e| Some(format!("tunnel send task panicked: {e}"))),
                };
                if let Some(msg) = terminal_err {
                    if let Ok(mut guard) = err_slot.lock() {
                        *guard = Some(msg);
                    }
                }
                ended.store(true, Ordering::Release);
                active.connection.close(0u32.into(), b"closed");
                // Give the current-thread runtime time to pump QUIC CONNECTION_CLOSE to the peer
                // before tearing down the underlying transport socket.
                tokio::time::sleep(Duration::from_millis(35)).await;
                active.path.close().await;
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
            }
        }
        ended.store(true, Ordering::Release);
    });
    runtime.shutdown_timeout(Duration::from_millis(200));
}

enum TransportPath {
    V3(punch::Path),
    LegacyV2(ice::Path),
    TcpRelay(tcp_relay::TcpRelayPath),
}

impl TransportPath {
    fn connection(&self) -> &Arc<dyn Conn + Send + Sync> {
        match self {
            Self::V3(p) => &p.connection,
            Self::LegacyV2(p) => &p.connection,
            Self::TcpRelay(p) => &p.conn,
        }
    }

    fn local(&self) -> SocketAddr {
        match self {
            Self::V3(p) => p.local,
            Self::LegacyV2(p) => p.local,
            Self::TcpRelay(p) => p.local,
        }
    }

    fn peer(&self) -> SocketAddr {
        match self {
            Self::V3(p) => p.peer,
            Self::LegacyV2(p) => p.peer,
            Self::TcpRelay(p) => p.peer,
        }
    }

    fn peer_label(&self) -> String {
        match self {
            Self::TcpRelay(p) => format!("tcp-relay:{}", p.peer),
            _ => self.peer().to_string(),
        }
    }

    fn fingerprint(&self) -> &str {
        match self {
            Self::V3(p) => &p.fingerprint,
            Self::LegacyV2(p) => &p.fingerprint,
            Self::TcpRelay(p) => &p.fingerprint,
        }
    }

    async fn close(self) {
        match self {
            Self::LegacyV2(path) => {
                if let Some(mux) = path._udp_mux {
                    let _ = webrtc_ice::udp_mux::UDPMux::close(mux.as_ref()).await;
                }
                let _ = tokio::time::timeout(Duration::from_millis(300), path.agent.close()).await;
            }
            Self::TcpRelay(path) => {
                let _ = tokio::time::timeout(Duration::from_millis(300), path.conn.close()).await;
            }
            Self::V3(_) => {}
        }
    }
}

struct ActiveSession {
    path: TransportPath,
    _endpoint: quinn::Endpoint,
    connection: quinn::Connection,
    from_ice: tokio::task::JoinHandle<Option<String>>,
    to_ice: tokio::task::JoinHandle<Option<String>>,
}

fn split_startup_budgets(
    total: Duration,
    mode: TransportPreference,
    has_tcp_relay: bool,
) -> (Duration, Option<Duration>) {
    match mode {
        TransportPreference::TcpRelay => {
            let tcp_budget = if total >= Duration::from_secs(20) {
                total.max(Duration::from_secs(25))
            } else {
                total
            };
            (Duration::ZERO, Some(tcp_budget))
        }
        TransportPreference::Auto if has_tcp_relay => {
            if total >= Duration::from_secs(20) {
                // Cap UDP hole-punching to 12s so blocked-UDP networks enter TCP relay
                // with a dedicated 25s pairing window (>22s connect_tcp_relay peer wait).
                (Duration::from_secs(12), Some(Duration::from_secs(25)))
            } else {
                let udp_budget = ((total * 2) / 5).max(Duration::from_millis(50));
                let tcp_budget = total
                    .saturating_sub(udp_budget)
                    .max(Duration::from_millis(50));
                (udp_budget, Some(tcp_budget))
            }
        }
        _ => (total, None),
    }
}

async fn establish_path(
    cfg: &Config,
    base: &str,
    secret: &[u8; 32],
    bound: Option<&(String, Arc<SocketBinder>)>,
    host_fp_ref: Option<&str>,
    stopping: Arc<AtomicBool>,
) -> Result<TransportPath, String> {
    let (udp_budget, tcp_budget) = split_startup_budgets(
        cfg.startup_timeout,
        cfg.transport_mode,
        cfg.tcp_relay_addr.is_some(),
    );

    if cfg.transport_mode == TransportPreference::TcpRelay {
        let addr = cfg
            .tcp_relay_addr
            .as_deref()
            .ok_or_else(|| "transportMode=tcp-relay requires tcpRelayAddr".to_string())?;
        let budget = tcp_budget.unwrap_or(cfg.startup_timeout);
        return tokio::time::timeout(
            budget,
            tcp_relay::connect_tcp_relay(
                addr,
                &cfg.lease.lease_id,
                &cfg.lease.ticket,
                cfg.role,
                host_fp_ref,
            ),
        )
        .await
        .map_err(|_| "tunnel path establishment timed out".to_string())?
        .map(TransportPath::TcpRelay);
    }

    let udp_stopping = Arc::new(AtomicBool::new(stopping.load(Ordering::Acquire)));
    let watch_src = stopping.clone();
    let watch_dst = udp_stopping.clone();
    let stop_watcher = tokio::spawn(async move {
        while !watch_dst.load(Ordering::Acquire) {
            if watch_src.load(Ordering::Acquire) {
                watch_dst.store(true, Ordering::Release);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    });

    let udp_phase_stop = udp_stopping.clone();
    let udp_timed = tokio::time::timeout(udp_budget, async move {
        if !cfg.allow_loopback_test {
            match punch::rendezvous_v3_with_gateway(
                base,
                &cfg.lease.lease_id,
                &cfg.lease.ticket,
                secret,
                cfg.role,
                host_fp_ref,
                bound.map(|(iface, binder)| (iface.as_str(), binder)),
                cfg.default_gateway_v4,
                udp_phase_stop.clone(),
            )
            .await
            {
                Ok(punch::RendezvousOutcome::Connected(path)) => return Ok(TransportPath::V3(path)),
                Ok(punch::RendezvousOutcome::FallbackToV2) => {}
                Err(err) => return Err(err),
            }
        }
        let bound_ref = bound.map(|(iface, binder)| (iface.as_str(), binder.as_ref()));
        ice::rendezvous(
            base,
            &cfg.lease.lease_id,
            &cfg.lease.ticket,
            secret,
            cfg.role,
            host_fp_ref,
            bound_ref,
            cfg.allow_loopback_test,
            udp_phase_stop,
        )
        .await
        .map(TransportPath::LegacyV2)
    })
    .await;

    udp_stopping.store(true, Ordering::Release);
    stop_watcher.abort();

    if stopping.load(Ordering::Acquire) {
        return Err("cancelled".to_string());
    }

    let udp_res = match udp_timed {
        Ok(res) => res,
        Err(_) => Err(if tcp_budget.is_some() {
            "UDP path timed out within Auto budget".to_string()
        } else {
            "tunnel path establishment timed out".to_string()
        }),
    };

    match udp_res {
        Ok(path) => Ok(path),
        Err(udp_err) => {
            if cfg.transport_mode == TransportPreference::Auto {
                if let (Some(addr), Some(relay_budget)) =
                    (cfg.tcp_relay_addr.as_deref(), tcp_budget)
                {
                    return match tokio::time::timeout(
                        relay_budget,
                        tcp_relay::connect_tcp_relay(
                            addr,
                            &cfg.lease.lease_id,
                            &cfg.lease.ticket,
                            cfg.role,
                            host_fp_ref,
                        ),
                    )
                    .await
                    {
                        Ok(Ok(path)) => Ok(TransportPath::TcpRelay(path)),
                        Ok(Err(tcp_err)) => {
                            Err(format!("{udp_err}; tcp-relay fallback failed: {tcp_err}"))
                        }
                        Err(_) => {
                            Err(format!("{udp_err}; tcp-relay fallback timed out"))
                        }
                    };
                }
            }
            Err(udp_err)
        }
    }
}

async fn establish(
    cfg: &Config,
    base: &str,
    secret: &[u8; 32],
    bound: Option<&(String, Arc<SocketBinder>)>,
    stopping: Arc<AtomicBool>,
) -> Result<(ActiveSession, ReadyInfo), String> {
    let host_cert = if cfg.role == Role::Host {
        Some(quic::generate_ephemeral_cert()?)
    } else {
        None
    };
    let host_fp_ref = host_cert.as_ref().map(|c| c.fingerprint.as_str());

    let path = establish_path(cfg, base, secret, bound, host_fp_ref, stopping).await?;

    let (quic_in, quic_recv) = asynchronous::channel(QUIC_QUEUE);
    let (quic_send, quic_out) = asynchronous::channel(QUIC_QUEUE);
    let (raw_in, raw_recv) = asynchronous::channel(MEDIA_IN_QUEUE);
    let (priority_send, priority_out) = asynchronous::channel(PRIORITY_OUT_QUEUE);
    let (video_send, video_out) = asynchronous::channel(VIDEO_OUT_QUEUE);
    let ice_overflow = Arc::new(AtomicU64::new(0));

    let peer_handle = path
        .connection()
        .as_any()
        .downcast_ref::<punch::PunchedConn>()
        .map(punch::PunchedConn::peer_handle)
        .unwrap_or_else(|| Arc::new(std::sync::RwLock::new(path.peer())));
    let on_authenticated_peer: Option<Arc<dyn Fn(SocketAddr) + Send + Sync>> = path
        .connection()
        .as_any()
        .downcast_ref::<punch::PunchedConn>()
        .map(|_| {
            let conn = path.connection().clone();
            Arc::new(move |src: SocketAddr| {
                if let Some(pc) = conn.as_any().downcast_ref::<punch::PunchedConn>() {
                    pc.update_peer(src);
                }
            }) as Arc<dyn Fn(SocketAddr) + Send + Sync>
        });

    struct AbortOnDrop(Option<tokio::task::JoinHandle<Option<String>>>);
    impl AbortOnDrop {
        fn disarm(mut self) -> tokio::task::JoinHandle<Option<String>> {
            self.0.take().expect("task handle already taken")
        }
    }
    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            if let Some(handle) = self.0.take() {
                handle.abort();
            }
        }
    }

    let webrtc_wire = Arc::new(AtomicBool::new(
        cfg.role == Role::Source
            && std::env::var("PIULINK_WEBRTC_WIRE").ok().as_deref() != Some("0"),
    ));
    let peer_dtls_seen = Arc::new(AtomicBool::new(false));
    let from_ice = AbortOnDrop(Some(tokio::spawn(read_ice(
        path.connection().clone(),
        path.peer(),
        quic_in,
        raw_in,
        ice_overflow.clone(),
        webrtc_wire.clone(),
        peer_dtls_seen.clone(),
    ))));
    let to_ice = AbortOnDrop(Some(tokio::spawn(write_ice(
        path.connection().clone(),
        quic_out,
        priority_out,
        video_out,
        cfg.role,
        webrtc_wire.clone(),
        peer_dtls_seen.clone(),
    ))));
    let socket = quic::Socket::new_roaming(path.local(), peer_handle, quic_send, quic_recv);

    let setup = async {
        let (endpoint, connection) = tokio::time::timeout(QUIC_HANDSHAKE_TIMEOUT, async {
            match cfg.role {
                Role::Source => quic::connect(socket, path.fingerprint(), cfg.idle_timeout).await,
                Role::Host => quic::accept(socket, host_cert.unwrap(), cfg.idle_timeout).await,
            }
        })
        .await
        .map_err(|_| "QUIC handshake timed out".to_string())??;

        let reverse = match tokio::time::timeout(
            QUIC_AUTH_TIMEOUT,
            quic::authenticate(
                &connection,
                cfg.role,
                &cfg.lease.lease_id,
                &cfg.client_id,
                cfg.peer_client_id(),
                path.fingerprint(),
                secret,
                cfg.reverse_file_transfer,
            ),
        )
        .await
        {
            Ok(Ok(rev)) => rev,
            Ok(Err(err)) => {
                connection.close(quic::APPLICATION_ERROR.into(), b"authentication failed");
                return Err(err);
            }
            Err(_) => {
                connection.close(quic::APPLICATION_ERROR.into(), b"authentication timed out");
                return Err("QUIC authentication timed out".to_string());
            }
        };

        let counters = Arc::new(raw::Counters::default());
        let (sender, receiver) = raw::pair_with_wire(
            secret,
            &cfg.lease.lease_id,
            cfg.role,
            &cfg.udp_ports,
            counters.clone(),
            webrtc_wire.clone(),
        );
        let fwd = forward::start_forwarders(
            cfg,
            &connection,
            reverse,
            sender,
            receiver,
            raw_recv,
            priority_send,
            video_send,
            on_authenticated_peer,
        )
        .await
        .map_err(|e| format!("start forwarders: {e}"))?;

        Ok::<_, String>((endpoint, connection, reverse, counters, fwd))
    }
    .await;

    let (endpoint, connection, reverse, counters, fwd) = match setup {
        Ok(v) => v,
        Err(err) => {
            drop(from_ice);
            drop(to_ice);
            path.close().await;
            return Err(err);
        }
    };

    let peer_str = path.peer_label();
    Ok((
        ActiveSession {
            path,
            _endpoint: endpoint,
            connection,
            from_ice: from_ice.disarm(),
            to_ice: to_ice.disarm(),
        },
        ReadyInfo {
            peer: peer_str,
            listen_host: fwd.listen_ip.to_string(),
            file_transfer_port: fwd.file_transfer_port,
            tcp_port_map: fwd.tcp_port_map,
            udp_port_map: fwd.udp_port_map,
            reverse_file_transfer: reverse,
            counters,
            tcp_streams: fwd.tcp_streams,
            ice_overflow,
        },
    ))
}

const DTLS_WRAP_HEADER_LEN: usize = 13;

pub(crate) fn is_dtls_wrapped_quic(buf: &[u8]) -> bool {
    if buf.len() <= DTLS_WRAP_HEADER_LEN {
        return false;
    }
    if buf[0] != 0x17 || buf[1] != 0xfe || buf[2] != 0xfd {
        return false;
    }
    let declared = u16::from_be_bytes([buf[11], buf[12]]) as usize;
    declared == buf.len() - DTLS_WRAP_HEADER_LEN
}

fn wrap_dtls_quic(packet: &[u8], seq: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(DTLS_WRAP_HEADER_LEN + packet.len());
    out.push(0x17); // DTLS Application Data
    out.push(0xfe); // DTLS 1.2 major
    out.push(0xfd); // DTLS 1.2 minor
    out.push(0x00); // epoch hi
    out.push(0x01); // epoch lo
    let seq_bytes = seq.to_be_bytes();
    out.extend_from_slice(&seq_bytes[2..8]); // 48-bit sequence number
    out.extend_from_slice(&(packet.len() as u16).to_be_bytes());
    out.extend_from_slice(packet);
    out
}

async fn read_ice(
    connection: Arc<dyn Conn + Send + Sync>,
    default_peer: SocketAddr,
    quic_in: asynchronous::Sender<(Vec<u8>, SocketAddr)>,
    raw_in: asynchronous::Sender<(Vec<u8>, SocketAddr)>,
    overflow: Arc<AtomicU64>,
    webrtc_wire: Arc<AtomicBool>,
    peer_dtls_seen: Arc<AtomicBool>,
) -> Option<String> {
    let mut packet = vec![0u8; 65535];
    let is_punched = connection
        .as_any()
        .downcast_ref::<punch::PunchedConn>()
        .is_some();
    loop {
        let (length, src) = if is_punched {
            match connection.recv_from(&mut packet).await {
                Ok(pair) => pair,
                Err(err) => return Some(format!("tunnel recv failed: {err}")),
            }
        } else {
            match connection.recv(&mut packet).await {
                Ok(length) => (length, default_peer),
                Err(err) => return Some(format!("tunnel recv failed: {err}")),
            }
        };
        if length == 0 {
            continue;
        }
        let payload = packet[..length].to_vec();
        if payload.len() == punch::PUNCH_FRAME_LEN && payload.starts_with(&punch::PUNCH_MAGIC) {
            continue;
        }
        if is_dtls_wrapped_quic(&payload) {
            peer_dtls_seen.store(true, Ordering::Relaxed);
            webrtc_wire.store(true, Ordering::Relaxed);
            if quic_in.try_send((payload[DTLS_WRAP_HEADER_LEN..].to_vec(), src)).is_err() {
                overflow.fetch_add(1, Ordering::Relaxed);
            }
        } else if raw::is_raw_wire(&payload) {
            if raw_in.try_send((payload, src)).is_err() {
                overflow.fetch_add(1, Ordering::Relaxed);
            }
        } else if quic_in.try_send((payload, src)).is_err() {
            overflow.fetch_add(1, Ordering::Relaxed);
        }
    }
}

const MAX_NETWORK_UNREACHABLE_DURATION: Duration = Duration::from_secs(15);

async fn write_ice(
    connection: Arc<dyn Conn + Send + Sync>,
    mut quic_out: asynchronous::Receiver<(Vec<u8>, SocketAddr)>,
    mut priority_out: asynchronous::Receiver<Vec<u8>>,
    mut video_out: asynchronous::Receiver<Vec<u8>>,
    role: Role,
    webrtc_wire: Arc<AtomicBool>,
    peer_dtls_seen: Arc<AtomicBool>,
) -> Option<String> {
    let is_punched = connection
        .as_any()
        .downcast_ref::<punch::PunchedConn>()
        .is_some();
    let started_at = Instant::now();
    let mut dtls_seq: u64 = 0;
    let mut unreachable_since: Option<Instant> = None;
    let mut priority_open = true;
    let mut video_open = true;
    let mut consecutive_quic = 0u8;
    const MAX_CONSECUTIVE_QUIC_BURST: u8 = 8;
    loop {
        let (packet, explicit_dst): (Vec<u8>, Option<SocketAddr>) = if consecutive_quic
            >= MAX_CONSECUTIVE_QUIC_BURST
            && (priority_open || video_open)
        {
            consecutive_quic = 0;
            if priority_open {
                if let Ok(p) = priority_out.try_recv() {
                    (p, None)
                } else if video_open {
                    if let Ok(p) = video_out.try_recv() {
                        (p, None)
                    } else {
                        tokio::select! {
                            biased;
                            packet = quic_out.recv() => match packet {
                                Some((p, dst)) => {
                                    consecutive_quic = consecutive_quic.saturating_add(1);
                                    (p, Some(dst))
                                }
                                None => return None,
                            },
                            packet = priority_out.recv(), if priority_open => match packet {
                                Some(p) => (p, None),
                                None => {
                                    priority_open = false;
                                    continue;
                                }
                            },
                            packet = video_out.recv(), if video_open => match packet {
                                Some(p) => (p, None),
                                None => {
                                    video_open = false;
                                    continue;
                                }
                            },
                        }
                    }
                } else {
                    tokio::select! {
                        biased;
                        packet = quic_out.recv() => match packet {
                            Some((p, dst)) => {
                                consecutive_quic = consecutive_quic.saturating_add(1);
                                (p, Some(dst))
                            }
                            None => return None,
                        },
                        packet = priority_out.recv(), if priority_open => match packet {
                            Some(p) => (p, None),
                            None => {
                                priority_open = false;
                                continue;
                            }
                        },
                    }
                }
            } else if let Ok(p) = video_out.try_recv() {
                (p, None)
            } else {
                tokio::select! {
                    biased;
                    packet = quic_out.recv() => match packet {
                        Some((p, dst)) => {
                            consecutive_quic = consecutive_quic.saturating_add(1);
                            (p, Some(dst))
                        }
                        None => return None,
                    },
                    packet = video_out.recv(), if video_open => match packet {
                        Some(p) => (p, None),
                        None => {
                            video_open = false;
                            continue;
                        }
                    },
                }
            }
        } else {
            tokio::select! {
                biased;
                packet = quic_out.recv() => match packet {
                    Some((p, dst)) => {
                        consecutive_quic = consecutive_quic.saturating_add(1);
                        (p, Some(dst))
                    }
                    None => return None,
                },
                packet = priority_out.recv(), if priority_open => match packet {
                    Some(p) => {
                        consecutive_quic = 0;
                        (p, None)
                    }
                    None => {
                        priority_open = false;
                        continue;
                    }
                },
                packet = video_out.recv(), if video_open => match packet {
                    Some(p) => {
                        consecutive_quic = 0;
                        (p, None)
                    }
                    None => {
                        video_open = false;
                        continue;
                    }
                },
            }
        };
        let wire_packet;
        let out_bytes: &[u8] = if explicit_dst.is_some() {
            if role == Role::Source
                && !peer_dtls_seen.load(Ordering::Relaxed)
                && started_at.elapsed() >= Duration::from_millis(800)
            {
                // Older Host did not respond to DTLS-wrapped QUIC Initial;
                // fall back seamlessly to legacy raw QUIC + 0x21 RawUDP.
                webrtc_wire.store(false, Ordering::Relaxed);
            }
            if webrtc_wire.load(Ordering::Relaxed) && packet.len() <= u16::MAX as usize {
                dtls_seq = dtls_seq.wrapping_add(1);
                wire_packet = wrap_dtls_quic(&packet, dtls_seq);
                &wire_packet
            } else {
                &packet
            }
        } else {
            &packet
        };
        let send_res = match explicit_dst {
            Some(dst) if is_punched => connection.send_to(out_bytes, dst).await,
            _ => connection.send(out_bytes).await,
        };
        match send_res {
            Ok(_) => {
                unreachable_since = None;
            }
            Err(err) if is_network_unreachable_error(&err) => {
                let since = *unreachable_since.get_or_insert_with(Instant::now);
                if since.elapsed() >= MAX_NETWORK_UNREACHABLE_DURATION {
                    return Some(format!("tunnel network unreachable: {err}"));
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
                continue;
            }
            Err(err) if is_transient_udp_send_error(&err) => {
                continue;
            }
            Err(err) => {
                return Some(format!("tunnel send failed: {err}"));
            }
        }
    }
}

fn is_network_unreachable_error(err: &webrtc_util::Error) -> bool {
    let webrtc_util::Error::Io(io_err) = err else {
        return false;
    };
    let io_err = &io_err.0;
    if matches!(
        io_err.kind(),
        std::io::ErrorKind::NetworkDown
            | std::io::ErrorKind::NetworkUnreachable
            | std::io::ErrorKind::HostUnreachable
            | std::io::ErrorKind::AddrNotAvailable
    ) {
        return true;
    }
    #[cfg(windows)]
    if matches!(
        io_err.raw_os_error(),
        Some(10049 | 10050 | 10051 | 10052 | 10065)
    ) {
        return true;
    }
    #[cfg(unix)]
    if matches!(
        io_err.raw_os_error(),
        Some(
            libc::ENETDOWN
                | libc::ENETUNREACH
                | libc::EHOSTDOWN
                | libc::EHOSTUNREACH
                | libc::EADDRNOTAVAIL
        )
    ) {
        return true;
    }
    false
}

fn is_transient_udp_send_error(err: &webrtc_util::Error) -> bool {
    let webrtc_util::Error::Io(io_err) = err else {
        return matches!(
            err,
            webrtc_util::Error::ErrPacketTooBig
                | webrtc_util::Error::ErrBufferFull
                | webrtc_util::Error::ErrTimeout
        );
    };
    let io_err = &io_err.0;
    if matches!(
        io_err.kind(),
        std::io::ErrorKind::WouldBlock
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::ConnectionAborted
    ) {
        return true;
    }
    #[cfg(windows)]
    if matches!(
        io_err.raw_os_error(),
        Some(996 | 997 | 10035 | 10036 | 10037 | 10040 | 10049 | 10050 | 10051 | 10052 | 10053 | 10054 | 10055 | 10061 | 10065)
    ) {
        return true;
    }
    #[cfg(unix)]
    if matches!(
        io_err.raw_os_error(),
        Some(libc::ENETDOWN | libc::EHOSTDOWN)
    ) {
        return true;
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    if matches!(io_err.raw_os_error(), Some(40 | 51 | 55 | 65)) {
        return true;
    }
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
    if matches!(io_err.raw_os_error(), Some(90 | 101 | 105 | 113)) {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::HashMap,
        io::{Read, Write},
        net::{
            TcpListener as StdTcpListener, TcpStream as StdTcpStream, UdpSocket as StdUdpSocket,
        },
    };

    #[test]
    fn source_and_host_tunnel_roundtrip_tcp_and_udp() {
        roundtrip_pair(false);
    }

    #[test]
    #[ignore = "requires the desktop test receiver port on loopback"]
    fn reverse_transfer_and_retire_with_receiver_reference() {
        roundtrip_pair(true);
    }

    fn roundtrip_pair(reverse: bool) {
        let receiver = reverse.then(|| {
            let listener = StdTcpListener::bind(("127.0.0.1", DESKTOP_FILE_RECEIVE_PORT)).unwrap();
            listener.set_nonblocking(true).unwrap();
            listener
        });
        // Spin up a tiny in-process signaling exchange server + mock Host TCP/UDP backend
        let sig_listener = StdTcpListener::bind("127.0.0.1:0").unwrap();
        let sig_port = sig_listener.local_addr().unwrap().port();
        let sig_stop = Arc::new(AtomicBool::new(false));
        let sig_stop_worker = sig_stop.clone();
        sig_listener.set_nonblocking(true).unwrap();

        let sig_thread = thread::spawn(move || {
            let mut offers: HashMap<String, Vec<serde_json::Value>> = HashMap::new();
            while !sig_stop_worker.load(Ordering::Acquire) {
                if let Ok((mut stream, _)) = sig_listener.accept() {
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut req = Vec::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        match stream.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                req.extend_from_slice(&buf[..n]);
                                if let Some(hdr_end) = req.windows(4).position(|w| w == b"\r\n\r\n")
                                {
                                    let hdr = String::from_utf8_lossy(&req[..hdr_end]);
                                    let clen = hdr
                                        .lines()
                                        .find_map(|l| {
                                            let (k, v) = l.split_once(':')?;
                                            k.eq_ignore_ascii_case("content-length")
                                                .then(|| v.trim().parse::<usize>().ok())?
                                        })
                                        .unwrap_or(0);
                                    if req.len() >= hdr_end + 4 + clen {
                                        let body = &req[hdr_end + 4..hdr_end + 4 + clen];
                                        let parsed: serde_json::Value =
                                            serde_json::from_slice(body).unwrap();
                                        let id = parsed["id"].as_str().unwrap().to_owned();
                                        let info = parsed["info"].clone();
                                        let list = offers.entry(id).or_default();
                                        if !list.iter().any(|x| x["user"] == info["user"]) {
                                            list.push(info.clone());
                                        }
                                        if let Some(other) =
                                            list.iter().find(|x| x["user"] != info["user"])
                                        {
                                            let out = serde_json::to_vec(other).unwrap();
                                            let reply = format!(
                                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                                out.len()
                                            );
                                            let _ = stream.write_all(reply.as_bytes());
                                            let _ = stream.write_all(&out);
                                        } else {
                                            let _ = stream.write_all(
                                                b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                            );
                                        }
                                        break;
                                    }
                                }
                            }
                            Err(_) => break,
                        }
                    }
                } else {
                    thread::sleep(Duration::from_millis(15));
                }
            }
        });

        // Keep the private IPv4 Host services separate from the IPv6 source listeners.
        let host_tcp = StdTcpListener::bind("127.0.0.1:0").unwrap();
        let tcp_port = host_tcp.local_addr().unwrap().port();
        thread::spawn(move || {
            if let Ok((mut s, _)) = host_tcp.accept() {
                let mut b = [0u8; 4];
                if s.read_exact(&mut b).is_ok() {
                    let _ = s.write_all(&[b[3], b[2], b[1], b[0]]);
                }
            }
        });

        let host_udp = StdUdpSocket::bind("127.0.0.1:0").unwrap();
        let udp_port = host_udp.local_addr().unwrap().port();
        thread::spawn(move || {
            let mut b = [0u8; 2048];
            if let Ok((n, peer)) = host_udp.recv_from(&mut b) {
                let _ = host_udp.send_to(&b[..n], peer);
            }
        });

        let key = URL_SAFE_NO_PAD.encode([42u8; 32]);
        let lease = Lease {
            service_base: format!("http://127.0.0.1:{sig_port}/piulink/"),
            lease_id: "lease-e2e-1".into(),
            ticket: "ticket-secret".into(),
            transport_key: key,
            source_client_id: "source".into(),
            host_client_id: "host".into(),
            expires_at: None,
        };

        let mut host_cfg = Config::from_input(
            InputConfig {
                lease: lease.clone(),
                client_id: "host".into(),
                role: Role::Host,
                listen_host: "127.0.0.1".into(),
                forward_host: "127.0.0.1".into(),
                private_companion: false,
                private_file_transfer_port: tcp_port,
                ephemeral_file_port: false,
                reverse_file_target_port: 0,
                tcp_ports: vec![FILE_TRANSFER_PORT],
                udp_ports: vec![udp_port],
                reverse_file_transfer: reverse,
                allow_ephemeral_port_fallback: false,
                default_gateway_v4: None,
                transport_mode: TransportPreference::Auto,
                tcp_relay_addr: None,
            },
            false,
            0,
        );
        host_cfg.allow_loopback_test = true;

        let mut src_cfg = Config::from_input(
            InputConfig {
                lease,
                client_id: "source".into(),
                role: Role::Source,
                listen_host: "::1".into(),
                forward_host: "127.0.0.1".into(),
                private_companion: false,
                private_file_transfer_port: 0,
                ephemeral_file_port: true,
                reverse_file_target_port: 0,
                tcp_ports: vec![FILE_TRANSFER_PORT],
                udp_ports: vec![udp_port],
                reverse_file_transfer: reverse,
                allow_ephemeral_port_fallback: false,
                default_gateway_v4: None,
                transport_mode: TransportPreference::Auto,
                tcp_relay_addr: None,
            },
            false,
            0,
        );
        src_cfg.allow_loopback_test = true;

        let host_handle = thread::spawn(move || TunnelSession::start(host_cfg, None));
        let src_session = TunnelSession::start(src_cfg, None).expect("source tunnel start");
        let host_session = host_handle.join().unwrap().expect("host tunnel start");

        assert!(src_session.alive());
        assert!(host_session.alive());

        // Verify TCP stream forwarding over QUIC
        let source_port = src_session.file_transfer_local_port();
        assert_ne!(source_port, FILE_TRANSFER_PORT);
        let bindings: serde_json::Value = unsafe {
            let raw = crate::c_abi::pl_tunnel_stats_json(&src_session);
            assert!(!raw.is_null());
            let parsed = serde_json::from_slice(std::ffi::CStr::from_ptr(raw).to_bytes());
            crate::c_abi::pl_tunnel_free_string(raw);
            parsed.unwrap()
        };
        assert!(bindings["TCPStreams"].is_number());
        assert_eq!(bindings["listenHost"], src_session.listen_host());
        assert_eq!(bindings["tcpPortMap"][FILE_TRANSFER_PORT.to_string()], source_port);
        assert_eq!(bindings["udpPortMap"][udp_port.to_string()], udp_port);
        let mut client_tcp = StdTcpStream::connect(("::1", source_port)).unwrap();
        client_tcp.write_all(&[1, 2, 3, 4]).unwrap();
        let mut tcp_reply = [0u8; 4];
        client_tcp.read_exact(&mut tcp_reply).unwrap();
        assert_eq!(tcp_reply, [4, 3, 2, 1]);

        // Verify fragmented RawUDP AES-256-GCM forwarding over ICE
        let client_udp = StdUdpSocket::bind("[::1]:0").unwrap();
        client_udp
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let big_payload = vec![0xABu8; 1380];
        client_udp.send_to(&big_payload, ("::1", udp_port)).unwrap();
        let mut udp_reply = vec![0u8; 2048];
        let (n, _) = client_udp.recv_from(&mut udp_reply).unwrap();
        assert_eq!(&udp_reply[..n], big_payload.as_slice());

        assert!(src_session.stats().udp_bytes_sent >= 1380);
        assert!(src_session.stats().udp_bytes_recv >= 1380);

        if let Some(listener) = receiver {
            assert!(host_session.supports_reverse_file_transfer());
            let port = host_session.file_transfer_local_port();
            assert_ne!(port, 0);
            let mut out = StdTcpStream::connect(("127.0.0.1", port)).unwrap();
            out.write_all(b"reverse").unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(4);
            let mut incoming = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                    Err(e) => panic!("reverse receiver: {e}"),
                }
            };
            incoming.set_nonblocking(false).unwrap();
            incoming.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut data = [0; 7];
            incoming.read_exact(&mut data).unwrap();
            assert_eq!(&data, b"reverse");
        }
        let src_session = Arc::new(src_session);
        let held_by_receiver = Arc::clone(&src_session);
        src_session.stop();
        assert!(!held_by_receiver.alive());
        assert_eq!(held_by_receiver.file_transfer_local_port(), 0);
        assert!(StdTcpStream::connect(("::1", source_port)).is_err());
        host_session.stop();
        sig_stop.store(true, Ordering::Release);
        let _ = sig_thread.join();
    }

    #[test]
    fn write_ice_prioritizes_control_and_audio_ahead_of_video_burst() {
        struct RecordingConn(Arc<Mutex<Vec<Vec<u8>>>>);

        #[async_trait::async_trait]
        impl Conn for RecordingConn {
            async fn connect(&self, _addr: SocketAddr) -> webrtc_util::Result<()> {
                Ok(())
            }
            async fn recv(&self, _buf: &mut [u8]) -> webrtc_util::Result<usize> {
                Ok(0)
            }
            async fn recv_from(&self, _buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
                Ok((0, "127.0.0.1:0".parse().unwrap()))
            }
            async fn send(&self, buf: &[u8]) -> webrtc_util::Result<usize> {
                self.0.lock().unwrap().push(buf.to_vec());
                Ok(buf.len())
            }
            async fn send_to(&self, buf: &[u8], _target: SocketAddr) -> webrtc_util::Result<usize> {
                self.send(buf).await
            }
            fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
                Ok("127.0.0.1:0".parse().unwrap())
            }
            fn remote_addr(&self) -> Option<SocketAddr> {
                None
            }
            async fn close(&self) -> webrtc_util::Result<()> {
                Ok(())
            }
            fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
                self
            }
        }

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let sent = Arc::new(Mutex::new(Vec::new()));
            let conn: Arc<dyn Conn + Send + Sync> = Arc::new(RecordingConn(sent.clone()));
            let (quic_tx, quic_rx) = asynchronous::channel(8);
            let (priority_tx, priority_rx) = asynchronous::channel(8);
            let (video_tx, video_rx) = asynchronous::channel(8);

            // Pre-fill video, priority, and quic queues before write_ice drains them.
            video_tx.try_send(b"video-1".to_vec()).unwrap();
            video_tx.try_send(b"video-2".to_vec()).unwrap();
            priority_tx.try_send(b"enet-rtt".to_vec()).unwrap();
            let dummy_peer: SocketAddr = "127.0.0.1:40000".parse().unwrap();
            quic_tx
                .try_send((b"quic-ctrl".to_vec(), dummy_peer))
                .unwrap();
            drop(video_tx);
            drop(priority_tx);
            // Closing quic_tx terminates write_ice after draining pending packets.
            let handle = tokio::spawn(write_ice(
                conn,
                quic_rx,
                priority_rx,
                video_rx,
                Role::Source,
                Arc::new(AtomicBool::new(false)),
                Arc::new(AtomicBool::new(false)),
            ));
            tokio::task::yield_now().await;
            drop(quic_tx);
            assert_eq!(handle.await.unwrap(), None);

            let observed = sent.lock().unwrap();
            assert_eq!(observed.len(), 4);
            assert_eq!(observed[0], b"quic-ctrl");
            assert_eq!(observed[1], b"enet-rtt");
            assert_eq!(observed[2], b"video-1");
            assert_eq!(observed[3], b"video-2");
        });
    }

    #[test]
    fn network_unreachable_budget_and_transient_send_errors() {
        assert_eq!(MAX_NETWORK_UNREACHABLE_DURATION, Duration::from_secs(15));
        for kind in [
            std::io::ErrorKind::NetworkDown,
            std::io::ErrorKind::NetworkUnreachable,
            std::io::ErrorKind::HostUnreachable,
            std::io::ErrorKind::AddrNotAvailable,
        ] {
            let err: webrtc_util::Error = std::io::Error::from(kind).into();
            assert!(
                is_network_unreachable_error(&err),
                "{kind:?} should trigger network unreachable circuit breaker"
            );
        }
        for kind in [
            std::io::ErrorKind::WouldBlock,
            std::io::ErrorKind::Interrupted,
            std::io::ErrorKind::ConnectionReset,
        ] {
            let err: webrtc_util::Error = std::io::Error::from(kind).into();
            assert!(
                !is_network_unreachable_error(&err),
                "{kind:?} should not be classified as network unreachable"
            );
        }
        #[cfg(windows)]
        {
            for code in [10049, 10050, 10051, 10052, 10065] {
                let err: webrtc_util::Error = std::io::Error::from_raw_os_error(code).into();
                assert!(
                    is_network_unreachable_error(&err),
                    "WSA error {code} should trigger network unreachable circuit breaker"
                );
            }
            for code in [10035, 10040, 10053, 10054, 10055, 10061] {
                let err: webrtc_util::Error = std::io::Error::from_raw_os_error(code).into();
                assert!(
                    !is_network_unreachable_error(&err),
                    "WSA error {code} should remain single-packet transient"
                );
            }
            for code in [10035, 10040, 10049, 10050, 10051, 10052, 10053, 10054, 10055, 10061, 10065]
            {
                let err: webrtc_util::Error = std::io::Error::from_raw_os_error(code).into();
                assert!(
                    is_transient_udp_send_error(&err),
                    "WSA error {code} should be transient"
                );
            }
        }
        #[cfg(unix)]
        {
            for code in [
                libc::ENETDOWN,
                libc::ENETUNREACH,
                libc::EHOSTDOWN,
                libc::EHOSTUNREACH,
                libc::EADDRNOTAVAIL,
            ] {
                let err: webrtc_util::Error = std::io::Error::from_raw_os_error(code).into();
                assert!(
                    is_network_unreachable_error(&err),
                    "errno {code} should trigger network unreachable circuit breaker"
                );
            }
            for code in [libc::ENOBUFS, libc::EMSGSIZE] {
                let err: webrtc_util::Error = std::io::Error::from_raw_os_error(code).into();
                assert!(
                    !is_network_unreachable_error(&err),
                    "errno {code} should remain single-packet transient"
                );
            }
        }
    }

    #[test]
    fn normalize_tolerates_clock_skew_within_24h_and_rejects_stale_leases() {
        let make_cfg = |expires_at: Option<OffsetDateTime>| {
            Config::from_input(
                InputConfig {
                    lease: Lease {
                        service_base: "https://47.93.41.226:8443/piulink/".into(),
                        lease_id: "0123456789abcdef0123456789abcdef".into(),
                        ticket: "a".repeat(64),
                        transport_key: URL_SAFE_NO_PAD.encode([7u8; 32]),
                        source_client_id: "source".into(),
                        host_client_id: "host".into(),
                        expires_at,
                    },
                    client_id: "source".into(),
                    role: Role::Source,
                    listen_host: "127.0.0.1".into(),
                    forward_host: "127.0.0.1".into(),
                    private_companion: false,
                    private_file_transfer_port: 0,
                    ephemeral_file_port: false,
                    reverse_file_target_port: 0,
                    tcp_ports: Vec::new(),
                    udp_ports: Vec::new(),
                    reverse_file_transfer: false,
                    allow_ephemeral_port_fallback: false,
                    default_gateway_v4: None,
                    transport_mode: TransportPreference::Auto,
                    tcp_relay_addr: None,
                },
                true,
                0,
            )
        };
        let valid = make_cfg(Some(OffsetDateTime::now_utc()));
        assert!(valid.default_gateway_v4.is_none());
        let json = serde_json::json!({
            "role": "source",
            "clientId": "source",
            "defaultGatewayV4": "192.168.1.1",
            "lease": {
                "serviceBase": "https://47.93.41.226:8443/piulink/",
                "leaseId": "0123456789abcdef0123456789abcdef",
                "ticket": "a".repeat(64),
                "transportKey": URL_SAFE_NO_PAD.encode([7u8; 32]),
                "sourceClientId": "source",
                "hostClientId": "host"
            }
        });
        let parsed: InputConfig = serde_json::from_value(json).expect("InputConfig with gateway");
        let cfg = Config::from_input(parsed, true, 0);
        assert!(!cfg.allow_ephemeral_port_fallback);
        assert_eq!(
            cfg.default_gateway_v4,
            Some(std::net::Ipv4Addr::new(192, 168, 1, 1))
        );
        let fallback_json = serde_json::json!({
            "role": "source",
            "clientId": "source",
            "allowEphemeralPortFallback": true,
            "lease": {
                "serviceBase": "https://47.93.41.226:8443/piulink/",
                "leaseId": "0123456789abcdef0123456789abcdef",
                "ticket": "a".repeat(64),
                "transportKey": URL_SAFE_NO_PAD.encode([7u8; 32]),
                "sourceClientId": "source",
                "hostClientId": "host"
            }
        });
        let fallback_parsed: InputConfig =
            serde_json::from_value(fallback_json).expect("InputConfig with fallback");
        assert!(Config::from_input(fallback_parsed, true, 0).allow_ephemeral_port_fallback);
        let bad_json = serde_json::json!({
            "role": "source",
            "clientId": "source",
            "defaultGatewayV4": "0.0.0.0",
            "lease": {
                "serviceBase": "https://47.93.41.226:8443/piulink/",
                "leaseId": "0123456789abcdef0123456789abcdef",
                "ticket": "a".repeat(64),
                "transportKey": URL_SAFE_NO_PAD.encode([7u8; 32]),
                "sourceClientId": "source",
                "hostClientId": "host"
            }
        });
        let bad_parsed: InputConfig =
            serde_json::from_value(bad_json).expect("InputConfig with unspecified gateway");
        assert!(Config::from_input(bad_parsed, true, 0)
            .default_gateway_v4
            .is_none());

        // Skewed local clock 8 hours ahead of server expires_at must still be accepted locally.
        let mut skewed = make_cfg(Some(OffsetDateTime::now_utc() - time::Duration::hours(8)));
        assert!(skewed.normalize(false).is_ok());

        // Clearly expired historical lease (>24h old) must still be rejected.
        let mut stale = make_cfg(Some(OffsetDateTime::now_utc() - time::Duration::hours(48)));
        assert_eq!(
            stale.normalize(false).unwrap_err(),
            "connection lease has expired"
        );
    }

    #[test]
    fn split_startup_budgets_reserves_independent_tcp_relay_window_in_auto_mode() {
        let (udp_no_relay, tcp_no_relay) =
            split_startup_budgets(Duration::from_secs(30), TransportPreference::Auto, false);
        assert_eq!(udp_no_relay, Duration::from_secs(30));
        assert!(tcp_no_relay.is_none());

        let (udp_auto, tcp_auto) =
            split_startup_budgets(Duration::from_secs(30), TransportPreference::Auto, true);
        assert_eq!(udp_auto, Duration::from_secs(12));
        assert_eq!(tcp_auto, Some(Duration::from_secs(25)));

        let (udp_bound, tcp_bound) =
            split_startup_budgets(Duration::from_secs(28), TransportPreference::Auto, true);
        assert_eq!(udp_bound, Duration::from_secs(12));
        assert_eq!(tcp_bound, Some(Duration::from_secs(25)));

        let (udp_forced, tcp_forced) = split_startup_budgets(
            Duration::from_secs(30),
            TransportPreference::TcpRelay,
            true,
        );
        assert_eq!(udp_forced, Duration::ZERO);
        assert_eq!(tcp_forced, Some(Duration::from_secs(30)));
    }

    #[test]
    fn auto_mode_falls_back_to_tcp_relay_when_udp_stalls_beyond_udp_sub_budget() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            // Blackhole HTTP signal server that stalls indefinitely to simulate blocked/stalled UDP phase.
            let stalled_http = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let stalled_http_addr = stalled_http.local_addr().unwrap();
            let _http_hold = tokio::spawn(async move {
                let mut held = Vec::new();
                while let Ok((sock, _)) = stalled_http.accept().await {
                    held.push(sock);
                }
            });

            // Local mock TCP relay server that pairs Source with Host fingerprint immediately.
            let relay_ln = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let relay_addr = relay_ln.local_addr().unwrap();
            let relay_srv = tokio::spawn(async move {
                let (sock, _) = relay_ln.accept().await.unwrap();
                let (r, mut w) = sock.into_split();
                let mut br = BufReader::new(r);
                let mut line = String::new();
                br.read_line(&mut line).await.unwrap();
                assert!(line.contains("\"role\":\"source\""));
                w.write_all(b"{\"ok\":true,\"peerFingerprint\":\"RELAYFP999\"}\n")
                    .await
                    .unwrap();
                // Keep peer socket alive briefly while test inspects TransportPath.
                tokio::time::sleep(Duration::from_millis(200)).await;
            });

            let mut cfg = Config::from_input(
                InputConfig {
                    lease: Lease {
                        service_base: format!("http://{stalled_http_addr}/piulink/"),
                        lease_id: "11111111-2222-3333-4444-555555555555".into(),
                        ticket: "0123456789abcdef0123456789abcdef".into(),
                        transport_key: URL_SAFE_NO_PAD.encode([9u8; 32]),
                        source_client_id: "source".into(),
                        host_client_id: "host".into(),
                        expires_at: None,
                    },
                    client_id: "source".into(),
                    role: Role::Source,
                    listen_host: "127.0.0.1".into(),
                    forward_host: "127.0.0.1".into(),
                    private_companion: false,
                    private_file_transfer_port: 0,
                    ephemeral_file_port: false,
                    reverse_file_target_port: 0,
                    tcp_ports: Vec::new(),
                    udp_ports: Vec::new(),
                    reverse_file_transfer: false,
                    allow_ephemeral_port_fallback: true,
                    default_gateway_v4: None,
                    transport_mode: TransportPreference::Auto,
                    tcp_relay_addr: Some(relay_addr.to_string()),
                },
                true,
                0,
            );
            cfg.allow_loopback_test = true;
            cfg.startup_timeout = Duration::from_millis(500);
            let (base, secret) = cfg.normalize(false).unwrap();

            let path = establish_path(
                &cfg,
                &base,
                &secret,
                None,
                None,
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .expect("Auto mode must fall back to TcpRelay instead of exhausting startup_timeout");
            match path {
                TransportPath::TcpRelay(tp) => assert_eq!(tp.fingerprint, "RELAYFP999"),
                _ => panic!("expected TransportPath::TcpRelay fallback"),
            }
            relay_srv.abort();
        });
    }
}
