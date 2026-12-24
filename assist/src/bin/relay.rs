use axum::{
    Router,
    extract::{
        ConnectInfo, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::Response,
    routing::get,
};
use piulink_assist::{Report, validate_single_line_command};
use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{sync::oneshot, time::timeout};

const DEFAULT_SESSION_TTL_SECS: u64 = 600;
const DEFAULT_MAX_COMMANDS_PER_SESSION: usize = 10;
const DEFAULT_MAX_SESSION_ROOMS: usize = 64;
const SESSION_MAX_FRAME_BYTES: usize = 8192;
const BRIDGE_RATE_WINDOW: Duration = Duration::from_secs(10);
const BRIDGE_RATE_MAX_FRAMES: usize = 30;
const FAILED_JOIN_CAP: usize = 4096;

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(default)
}

fn session_ttl() -> Duration {
    Duration::from_secs(env_usize("PIULINK_ASSIST_SESSION_TTL_SECS", DEFAULT_SESSION_TTL_SECS as usize) as u64)
}

fn max_commands_per_session() -> usize {
    env_usize("PIULINK_ASSIST_MAX_COMMANDS", DEFAULT_MAX_COMMANDS_PER_SESSION)
}

fn max_session_rooms() -> usize {
    env_usize("PIULINK_ASSIST_MAX_ROOMS", DEFAULT_MAX_SESSION_ROOMS)
}

#[derive(Default)]
struct FailedJoinTracker {
    entries: HashMap<IpAddr, (u32, Instant)>,
}

impl FailedJoinTracker {
    fn record_failure(&mut self, ip: IpAddr, now: Instant) -> Duration {
        if self.entries.len() >= FAILED_JOIN_CAP && !self.entries.contains_key(&ip) {
            self.entries
                .retain(|_, (_, ts)| now.saturating_duration_since(*ts) < Duration::from_secs(300));
            if self.entries.len() >= FAILED_JOIN_CAP {
                if let Some(oldest_ip) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, (_, ts))| *ts)
                    .map(|(&k, _)| k)
                {
                    self.entries.remove(&oldest_ip);
                }
            }
        }
        let entry = self.entries.entry(ip).or_insert((0, now));
        entry.0 = entry.0.saturating_add(1);
        entry.1 = now;
        let delay_ms = u64::from(entry.0.min(16)) * 150;
        Duration::from_millis(delay_ms)
    }

    fn clear(&mut self, ip: IpAddr) {
        self.entries.remove(&ip);
    }
}

struct FrameRateLimiter {
    window: Duration,
    max_frames: usize,
    timestamps: VecDeque<Instant>,
}

impl FrameRateLimiter {
    fn new(window: Duration, max_frames: usize) -> Self {
        Self {
            window,
            max_frames,
            timestamps: VecDeque::with_capacity(max_frames),
        }
    }

    fn allow(&mut self, now: Instant) -> bool {
        while let Some(&front) = self.timestamps.front() {
            if now.saturating_duration_since(front) >= self.window {
                self.timestamps.pop_front();
            } else {
                break;
            }
        }
        if self.timestamps.len() >= self.max_frames {
            return false;
        }
        self.timestamps.push_back(now);
        true
    }
}

#[derive(Clone)]
struct AppState {
    rooms: Arc<Mutex<HashMap<String, oneshot::Sender<WebSocket>>>>,
    session_rooms: Arc<Mutex<HashMap<String, oneshot::Sender<WebSocket>>>>,
    assist_key: Arc<str>,
    failed_joins: Arc<Mutex<FailedJoinTracker>>,
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        let ab = *a.get(i).unwrap_or(&0);
        let bb = *b.get(i).unwrap_or(&0);
        diff |= (ab ^ bb) as usize;
    }
    diff == 0
}

async fn backoff_failed_join(tracker: &Mutex<FailedJoinTracker>, ip: IpAddr) {
    let delay = tracker
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .record_failure(ip, Instant::now());
    tokio::time::sleep(delay).await;
}

async fn send(s: &mut WebSocket, t: &str) -> Option<()> {
    timeout(
        Duration::from_secs(5),
        s.send(Message::Text(t.to_owned().into())),
    )
    .await
    .ok()?
    .ok()
}
async fn read(s: &mut WebSocket) -> Option<String> {
    match s.recv().await?.ok()? {
        Message::Text(t) => Some(t.to_string()),
        _ => None,
    }
}
async fn user(mut s: WebSocket, state: AppState) -> Option<()> {
    let (tx, rx) = oneshot::channel();
    let code = format!("{:08}", rand::random_range(0..100000000));
    {
        let mut m = state.rooms.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() >= 64 || m.contains_key(&code) {
            return None;
        }
        m.insert(code.clone(), tx);
    }
    let result = timeout(Duration::from_secs(600), async {
        send(&mut s, &code).await?;
        tokio::select! {r=rx=>r.ok(),_=s.recv()=>None}
    })
    .await;
    {
        let mut m = state.rooms.lock().unwrap_or_else(|e| e.into_inner());
        if m.get(&code).is_some_and(|v| v.is_closed()) {
            m.remove(&code);
        }
    }
    let mut op = result.ok()??;
    eprintln!("operator=owner requested");
    send(&mut s, "owner").await?;
    let data = tokio::select! {r=timeout(Duration::from_secs(120),read(&mut s))=>r.ok()??,_=op.recv()=>return None};
    if data == "deny" {
        eprintln!("denied");
        return send(&mut op, "denied").await;
    }
    let report: Report = serde_json::from_str(&data).ok()?;
    send(&mut op, &serde_json::to_string(&report).ok()?).await?;
    eprintln!("operator=owner report forwarded");
    send(&mut s, "sent").await
}
async fn join(mut s: WebSocket, state: AppState, peer_ip: IpAddr) -> Option<()> {
    let auth = timeout(Duration::from_secs(5), read(&mut s)).await.ok()??;
    let (key, code) = auth.split_once(' ')?;
    if !constant_time_eq(key.as_bytes(), state.assist_key.as_bytes()) {
        eprintln!("auth rejected");
        backoff_failed_join(&state.failed_joins, peer_ip).await;
        return send(&mut s, "unauthorized").await;
    }
    let tx = state
        .rooms
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(code);
    if let Some(tx) = tx {
        if let Err(back) = tx.send(s) {
            s = back
        } else {
            state
                .failed_joins
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear(peer_ip);
            return Some(());
        }
    }
    backoff_failed_join(&state.failed_joins, peer_ip).await;
    send(&mut s, "invalid").await
}
fn validate_session_frame(raw: &str, from_user: bool, cmd_count: &mut usize) -> Result<bool, &'static str> {
    let val: serde_json::Value = serde_json::from_str(raw).map_err(|_| "invalid json")?;
    let obj = val.as_object().ok_or("frame must be object")?;
    let ty = obj.get("type").and_then(|v| v.as_str()).ok_or("missing type")?;
    let payload = obj
        .get("payload")
        .and_then(|v| v.as_object())
        .ok_or("missing payload")?;

    if ty == "session_close" {
        return Ok(true);
    }

    if from_user {
        match ty {
            "session_init" | "stream_snapshot" | "user_message" | "command_output" => Ok(false),
            _ => Err("forbidden client frame type"),
        }
    } else {
        match ty {
            "bot_message" => Ok(false),
            "command_proposal" => {
                if *cmd_count >= max_commands_per_session() {
                    return Err("command proposal limit reached");
                }
                let cmd = payload
                    .get("command")
                    .and_then(|v| v.as_str())
                    .ok_or("missing command")?;
                let expl = payload
                    .get("explanation")
                    .and_then(|v| v.as_str())
                    .ok_or("missing explanation")?;
                if expl.trim().is_empty() {
                    return Err("empty explanation");
                }
                validate_single_line_command(cmd)?;
                let risk = payload.get("risk").and_then(|v| v.as_str()).unwrap_or("");
                if !matches!(risk, "read_only" | "service" | "config") {
                    return Err("invalid risk");
                }
                *cmd_count += 1;
                Ok(false)
            }
            _ => Err("forbidden operator frame type"),
        }
    }
}

async fn run_interactive_bridge(mut user_ws: WebSocket, mut op_ws: WebSocket) {
    let mut cmd_count = 0usize;
    let mut user_limiter = FrameRateLimiter::new(BRIDGE_RATE_WINDOW, BRIDGE_RATE_MAX_FRAMES);
    let mut op_limiter = FrameRateLimiter::new(BRIDGE_RATE_WINDOW, BRIDGE_RATE_MAX_FRAMES);
    let _ = timeout(session_ttl(), async {
        loop {
            tokio::select! {
                msg = user_ws.recv() => {
                    let Some(Ok(Message::Text(text))) = msg else { break; };
                    if !user_limiter.allow(Instant::now()) {
                        eprintln!("session user rate limit exceeded");
                        break;
                    }
                    match validate_session_frame(&text, true, &mut cmd_count) {
                        Ok(is_close) => {
                            if send(&mut op_ws, &text).await.is_none() || is_close {
                                break;
                            }
                        }
                        Err(reason) => {
                            eprintln!("session user frame rejected: {reason}");
                            break;
                        }
                    }
                }
                msg = op_ws.recv() => {
                    let Some(Ok(Message::Text(text))) = msg else { break; };
                    if !op_limiter.allow(Instant::now()) {
                        eprintln!("session operator rate limit exceeded");
                        break;
                    }
                    match validate_session_frame(&text, false, &mut cmd_count) {
                        Ok(is_close) => {
                            if send(&mut user_ws, &text).await.is_none() || is_close {
                                break;
                            }
                        }
                        Err(reason) => {
                            eprintln!("session operator frame rejected: {reason}");
                            break;
                        }
                    }
                }
            }
        }
    })
    .await;
}

async fn session_user(mut s: WebSocket, state: AppState) -> Option<()> {
    let (tx, rx) = oneshot::channel();
    let code = format!("{:08}", rand::random_range(0..100000000));
    {
        let mut m = state.session_rooms.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() >= max_session_rooms() || m.contains_key(&code) {
            return None;
        }
        m.insert(code.clone(), tx);
    }
    let result = timeout(session_ttl(), async {
        send(&mut s, &code).await?;
        tokio::select! { r = rx => r.ok(), _ = s.recv() => None }
    })
    .await;
    {
        let mut m = state.session_rooms.lock().unwrap_or_else(|e| e.into_inner());
        if m.get(&code).is_some_and(|v| v.is_closed()) {
            m.remove(&code);
        }
    }
    let mut op = result.ok()??;
    eprintln!("session=owner connected");
    send(&mut s, "session_ready").await?;
    send(&mut op, "session_ready").await?;
    run_interactive_bridge(s, op).await;
    eprintln!("session=owner closed");
    Some(())
}

async fn session_join(mut s: WebSocket, state: AppState, peer_ip: IpAddr) -> Option<()> {
    let auth = timeout(Duration::from_secs(5), read(&mut s)).await.ok()??;
    let (key, code) = auth.split_once(' ')?;
    if !constant_time_eq(key.as_bytes(), state.assist_key.as_bytes()) {
        eprintln!("session auth rejected");
        backoff_failed_join(&state.failed_joins, peer_ip).await;
        return send(&mut s, "unauthorized").await;
    }
    let tx = state
        .session_rooms
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(code);
    if let Some(tx) = tx {
        if let Err(back) = tx.send(s) {
            s = back;
        } else {
            state
                .failed_joins
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear(peer_ip);
            return Some(());
        }
    }
    backoff_failed_join(&state.failed_joins, peer_ip).await;
    send(&mut s, "invalid").await
}

async fn upgrade(
    ws: WebSocketUpgrade,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    State(m): State<AppState>,
    uri: axum::http::Uri,
) -> Response {
    let peer_ip = peer.ip();
    let is_session = uri.path().starts_with("/session/");
    let max_bytes = if is_session {
        SESSION_MAX_FRAME_BYTES
    } else {
        2048
    };
    ws.max_frame_size(max_bytes)
        .max_message_size(max_bytes)
        .on_upgrade(move |s| async move {
            match uri.path() {
                "/user" => {
                    user(s, m).await;
                }
                "/session/user" => {
                    session_user(s, m).await;
                }
                "/session/join" => {
                    session_join(s, m, peer_ip).await;
                }
                _ => {
                    join(s, m, peer_ip).await;
                }
            }
        })
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

#[tokio::main]
async fn main() {
    let assist_key: Arc<str> = std::env::var("ASSIST_KEY")
        .expect("ASSIST_KEY must be set")
        .into();
    assert!(assist_key.len() >= 32, "ASSIST_KEY must be at least 32 bytes");
    let bind_addr = std::env::var("PIULINK_ASSIST_BIND")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "127.0.0.1:5187".to_string());
    let state = AppState {
        rooms: Arc::new(Mutex::new(HashMap::new())),
        session_rooms: Arc::new(Mutex::new(HashMap::new())),
        assist_key,
        failed_joins: Arc::new(Mutex::new(FailedJoinTracker::default())),
    };
    let app = Router::new()
        .route("/user", get(upgrade))
        .route("/join", get(upgrade))
        .route("/session/user", get(upgrade))
        .route("/session/join", get(upgrade))
        .route("/health", get(|| async { "ok" }))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind(&bind_addr).await.unwrap();
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_join_tracker_is_scoped_per_ip() {
        let mut t = FailedJoinTracker::default();
        let ip_a: IpAddr = "192.0.2.1".parse().unwrap();
        let ip_b: IpAddr = "192.0.2.2".parse().unwrap();
        let now = Instant::now();
        assert_eq!(t.record_failure(ip_a, now), Duration::from_millis(150));
        assert_eq!(t.record_failure(ip_a, now), Duration::from_millis(300));
        assert_eq!(t.record_failure(ip_b, now), Duration::from_millis(150));
        t.clear(ip_b);
        assert_eq!(t.record_failure(ip_a, now), Duration::from_millis(450));
    }

    #[test]
    fn frame_rate_limiter_enforces_window() {
        let mut lim = FrameRateLimiter::new(Duration::from_secs(10), 2);
        let t0 = Instant::now();
        assert!(lim.allow(t0));
        assert!(lim.allow(t0 + Duration::from_secs(1)));
        assert!(!lim.allow(t0 + Duration::from_secs(2)));
        assert!(lim.allow(t0 + Duration::from_secs(11)));
    }
}
