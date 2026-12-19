use axum::{
    Router,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::Response,
    routing::get,
};
use piulink_assist::{Report, validate_single_line_command};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{sync::oneshot, time::timeout};

const SESSION_TTL: Duration = Duration::from_secs(600);
const MAX_COMMANDS_PER_SESSION: usize = 10;
const SESSION_MAX_FRAME_BYTES: usize = 8192;

#[derive(Clone)]
struct AppState {
    rooms: Arc<Mutex<HashMap<String, oneshot::Sender<WebSocket>>>>,
    session_rooms: Arc<Mutex<HashMap<String, oneshot::Sender<WebSocket>>>>,
    assist_key: Arc<str>,
    failed_joins: Arc<AtomicU64>,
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

async fn backoff_failed_join(counter: &AtomicU64) {
    let n = counter.fetch_add(1, Ordering::Relaxed).saturating_add(1);
    let delay_ms = (n.min(16)) * 150;
    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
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
async fn join(mut s: WebSocket, state: AppState) -> Option<()> {
    let auth = timeout(Duration::from_secs(5), read(&mut s)).await.ok()??;
    let (key, code) = auth.split_once(' ')?;
    if !constant_time_eq(key.as_bytes(), state.assist_key.as_bytes()) {
        eprintln!("auth rejected");
        backoff_failed_join(&state.failed_joins).await;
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
            state.failed_joins.store(0, Ordering::Relaxed);
            return Some(());
        }
    }
    backoff_failed_join(&state.failed_joins).await;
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
                if *cmd_count >= MAX_COMMANDS_PER_SESSION {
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
    let _ = timeout(SESSION_TTL, async {
        loop {
            tokio::select! {
                msg = user_ws.recv() => {
                    let Some(Ok(Message::Text(text))) = msg else { break; };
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
        if m.len() >= 64 || m.contains_key(&code) {
            return None;
        }
        m.insert(code.clone(), tx);
    }
    let result = timeout(SESSION_TTL, async {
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

async fn session_join(mut s: WebSocket, state: AppState) -> Option<()> {
    let auth = timeout(Duration::from_secs(5), read(&mut s)).await.ok()??;
    let (key, code) = auth.split_once(' ')?;
    if !constant_time_eq(key.as_bytes(), state.assist_key.as_bytes()) {
        eprintln!("session auth rejected");
        backoff_failed_join(&state.failed_joins).await;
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
            state.failed_joins.store(0, Ordering::Relaxed);
            return Some(());
        }
    }
    backoff_failed_join(&state.failed_joins).await;
    send(&mut s, "invalid").await
}

async fn upgrade(ws: WebSocketUpgrade, State(m): State<AppState>, uri: axum::http::Uri) -> Response {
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
                    session_join(s, m).await;
                }
                _ => {
                    join(s, m).await;
                }
            }
        })
}
#[tokio::main]
async fn main() {
    let assist_key: Arc<str> = std::env::var("ASSIST_KEY")
        .expect("ASSIST_KEY must be set")
        .into();
    assert!(assist_key.len() >= 32, "ASSIST_KEY must be at least 32 bytes");
    let state = AppState {
        rooms: Arc::new(Mutex::new(HashMap::new())),
        session_rooms: Arc::new(Mutex::new(HashMap::new())),
        assist_key,
        failed_joins: Arc::new(AtomicU64::new(0)),
    };
    let app = Router::new()
        .route("/user", get(upgrade))
        .route("/join", get(upgrade))
        .route("/session/user", get(upgrade))
        .route("/session/join", get(upgrade))
        .route("/health", get(|| async { "ok" }))
        .with_state(state);
    axum::serve(
        tokio::net::TcpListener::bind("127.0.0.1:5187")
            .await
            .unwrap(),
        app,
    )
    .await
    .unwrap();
}
