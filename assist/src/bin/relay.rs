use axum::{
    Router,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::Response,
    routing::get,
};
use piulink_assist::Report;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::oneshot, time::timeout};
type Rooms = Arc<Mutex<HashMap<String, oneshot::Sender<WebSocket>>>>;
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
async fn user(mut s: WebSocket, rooms: Rooms) -> Option<()> {
    let (tx, rx) = oneshot::channel();
    let code = format!("{:08}", rand::random_range(0..100000000));
    {
        let mut m = rooms.lock().unwrap();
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
        let mut m = rooms.lock().unwrap();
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
async fn join(mut s: WebSocket, rooms: Rooms) -> Option<()> {
    let auth = timeout(Duration::from_secs(5), read(&mut s)).await.ok()??;
    let (key, code) = auth.split_once(' ')?;
    if key != std::env::var("ASSIST_KEY").ok()? {
        eprintln!("auth rejected");
        return send(&mut s, "unauthorized").await;
    }
    let tx = rooms.lock().unwrap().remove(code);
    if let Some(tx) = tx {
        if let Err(back) = tx.send(s) {
            s = back
        } else {
            return Some(());
        }
    }
    send(&mut s, "invalid").await
}
async fn upgrade(ws: WebSocketUpgrade, State(m): State<Rooms>, uri: axum::http::Uri) -> Response {
    ws.max_frame_size(2048)
        .max_message_size(2048)
        .on_upgrade(move |s| async move {
            if uri.path() == "/user" {
                user(s, m).await;
            } else {
                join(s, m).await;
            }
        })
}
#[tokio::main]
async fn main() {
    assert!(std::env::var("ASSIST_KEY").unwrap().len() >= 32);
    let app = Router::new()
        .route("/user", get(upgrade))
        .route("/join", get(upgrade))
        .route("/health", get(|| async { "ok" }))
        .with_state(Rooms::default());
    axum::serve(
        tokio::net::TcpListener::bind("127.0.0.1:5187")
            .await
            .unwrap(),
        app,
    )
    .await
    .unwrap();
}
