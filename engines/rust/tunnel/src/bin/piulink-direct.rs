use piulink_tunnel::{
    assist_p2p, qos_probe, updates, Config, InputConfig, Role, Stats, TunnelSession,
    DESKTOP_FILE_RECEIVE_PORT,
};
use serde::Serialize;
use std::{
    env,
    io::{self, BufRead, Read, Write},
    process,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::Duration,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Event<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer: Option<&'a str>,
    #[serde(skip_serializing_if = "is_zero")]
    file_transfer_port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    listen_host: Option<&'a str>,
    #[serde(skip_serializing_if = "is_zero")]
    companion_port: u16,
    #[serde(skip_serializing_if = "is_false")]
    reverse_file_transfer: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stats: Option<Stats>,
}

fn is_zero(v: &u16) -> bool {
    *v == 0
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn write_event(ev: &Event<'_>) {
    if let Ok(mut payload) = serde_json::to_vec(ev) {
        payload.push(b'\n');
        let _ = io::stdout().write_all(&payload);
        let _ = io::stdout().flush();
    }
}

fn failure_reason(msg: &str) -> &'static str {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("timed out") || lower.contains("timeout") || lower.contains("deadline") {
        "timeout"
    } else if lower.contains("ice checks failed")
        || lower.contains("no direct udp candidates")
        || lower.contains("cancelled")
    {
        "unreachable"
    } else {
        "unknown"
    }
}

fn main() {
    if let Err(err) = run() {
        write_event(&Event {
            kind: "error",
            reason: Some(failure_reason(&err)),
            message: Some(&err),
            peer: None,
            file_transfer_port: 0,
            listen_host: None,
            companion_port: 0,
            reverse_file_transfer: false,
            stats: None,
        });
        process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args_os()
        .map(|a| a.into_string().map_err(|_| "invalid UTF-8 CLI argument".to_string()))
        .collect::<Result<_, _>>()?;
    if args.get(1).map(String::as_str) == Some("--assist-p2p") {
        return run_assist_p2p();
    }
    if args.get(1).map(String::as_str) == Some("qos-probe") {
        return run_qos_probe(&args[2..]);
    }
    if args.get(1).map(String::as_str) == Some("update") {
        let sub = &args[2..];
        match sub.first().map(String::as_str) {
            Some("check") if sub.len() == 3 => {
                let res = updates::check(&sub[1], &sub[2])?;
                let mut out = serde_json::to_vec(&res).map_err(|e| e.to_string())?;
                out.push(b'\n');
                io::stdout().write_all(&out).map_err(|e| e.to_string())?;
                return Ok(());
            }
            Some("prepare") if sub.len() == 5 => {
                let res = updates::prepare(&sub[1], &sub[2], &sub[3], &sub[4])?;
                let mut out = serde_json::to_vec(&res).map_err(|e| e.to_string())?;
                out.push(b'\n');
                io::stdout().write_all(&out).map_err(|e| e.to_string())?;
                return Ok(());
            }
            Some("prepare-confirmed") if sub.len() == 7 => {
                let res = updates::prepare_confirmed(
                    &sub[1], &sub[2], &sub[3], &sub[4], &sub[5], &sub[6],
                )?;
                let mut out = serde_json::to_vec(&res).map_err(|e| e.to_string())?;
                out.push(b'\n');
                io::stdout().write_all(&out).map_err(|e| e.to_string())?;
                return Ok(());
            }
            _ => {
                return Err(
                    "usage: update check CHANNEL INSTALLED | update prepare CHANNEL INSTALLED CACHE BASE | update prepare-confirmed CHANNEL INSTALLED CACHE BASE VERSION SHA256".into(),
                );
            }
        }
    }

    let mut raw_cfg = Vec::new();
    let mut stdin = io::stdin();
    // Read JSON config object from stdin; keep stdin open afterward so parent closing stdin cancels session.
    // InputConfig ends at matching outer brace or EOF up to 64 KiB.
    read_one_json_object(&mut stdin, 64 << 10, &mut raw_cfg)
        .map_err(|e| format!("read tunnel configuration from stdin: {e}"))?;
    let input: InputConfig = serde_json::from_slice(&raw_cfg)
        .map_err(|e| format!("read tunnel configuration from stdin: {e}"))?;

    let desktop_files = args.len() == 2 && args[1] == "--windows-file-transfer";
    if desktop_files && input.role != Role::Source {
        return Err("Windows file transfer mode requires the source role".into());
    }
    let receiver_port = if desktop_files {
        DESKTOP_FILE_RECEIVE_PORT
    } else {
        0
    };
    let mut cfg = Config::from_input(input, desktop_files, receiver_port);
    if desktop_files {
        cfg.reverse_file_transfer = true;
    }

    let cancelled = Arc::new(AtomicBool::new(false));
    let active_session: Arc<Mutex<Option<Arc<TunnelSession>>>> = Arc::new(Mutex::new(None));
    let stdin_cancelled = cancelled.clone();
    thread::spawn(move || {
        let mut sink = [0u8; 512];
        while matches!(io::stdin().read(&mut sink), Ok(n) if n > 0) {}
        stdin_cancelled.store(true, Ordering::Release);
    });

    // Install SIGINT and (on Unix/macOS) SIGTERM handlers BEFORE TunnelSession::start so signals
    // arriving during startup or shutdown cleanly cancel and flush QUIC CONNECTION_CLOSE.
    let (sig_ready_tx, sig_ready_rx) = mpsc::sync_channel::<()>(1);
    let sig_flag = cancelled.clone();
    let sig_session = active_session.clone();
    thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
        else {
            let _ = sig_ready_tx.send(());
            return;
        };
        rt.block_on(async move {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{signal, SignalKind};
                let mut sigterm = signal(SignalKind::terminate()).ok();
                let _ = sig_ready_tx.send(());
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = async {
                        if let Some(ref mut term) = sigterm {
                            let _ = term.recv().await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => {}
                }
            }
            #[cfg(not(unix))]
            {
                let _ = sig_ready_tx.send(());
                let _ = tokio::signal::ctrl_c().await;
            }
            sig_flag.store(true, Ordering::Release);
            if let Ok(guard) = sig_session.lock() {
                if let Some(ref sess) = *guard {
                    sess.stop();
                }
            }
        });
    });
    let _ = sig_ready_rx.recv();

    let source = cfg.role == Role::Source;
    let session = match TunnelSession::start(cfg, Some(&cancelled)) {
        Ok(s) => Arc::new(s),
        Err(_) if cancelled.load(Ordering::Acquire) => return Ok(()),
        Err(e) => return Err(e),
    };
    if let Ok(mut guard) = active_session.lock() {
        *guard = Some(session.clone());
    }
    if cancelled.load(Ordering::Acquire) {
        session.stop();
        return Ok(());
    }

    write_event(&Event {
        kind: "ready",
        reason: None,
        message: None,
        peer: Some(session.peer_address()),
        file_transfer_port: session.file_transfer_local_port(),
        listen_host: source.then(|| session.listen_host()),
        companion_port: if source { session.local_tcp_port(48011) } else { 0 },
        reverse_file_transfer: session.supports_reverse_file_transfer(),
        stats: None,
    });

    let mut elapsed_ms = 0u64;
    while session.alive() {
        if cancelled.load(Ordering::Acquire) {
            session.stop();
            return Ok(());
        }
        thread::sleep(Duration::from_millis(200));
        elapsed_ms += 200;
        if elapsed_ms >= 10_000 {
            elapsed_ms = 0;
            write_event(&Event {
                kind: "stats",
                reason: None,
                message: None,
                peer: None,
                file_transfer_port: 0,
                listen_host: None,
                companion_port: 0,
                reverse_file_transfer: false,
                stats: Some(session.stats()),
            });
        }
    }

    if cancelled.load(Ordering::Acquire) {
        session.stop();
        Ok(())
    } else {
        session.wait()
    }
}

fn read_one_json_object<R: Read>(reader: &mut R, limit: usize, out: &mut Vec<u8>) -> io::Result<()> {
    let mut depth = 0usize;
    let mut started = false;
    let mut in_string = false;
    let mut escaped = false;
    let mut total_read = 0usize;
    let mut byte = [0u8; 1];

    while total_read < limit {
        match reader.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => {
                total_read += 1;
                let b = byte[0];
                if !started {
                    if b.is_ascii_whitespace() {
                        continue;
                    }
                    if b != b'{' {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "expected JSON object",
                        ));
                    }
                    started = true;
                    depth = 1;
                    out.push(b);
                    continue;
                }
                out.push(b);
                if in_string {
                    if escaped {
                        escaped = false;
                    } else if b == b'\\' {
                        escaped = true;
                    } else if b == b'"' {
                        in_string = false;
                    }
                } else {
                    match b {
                        b'"' => in_string = true,
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                return Ok(());
                            }
                        }
                        _ => {}
                    }
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    if started && depth == 0 {
        Ok(())
    } else if total_read >= limit {
        Err(io::Error::new(io::ErrorKind::InvalidData, "JSON input exceeds limit"))
    } else {
        Err(io::Error::new(io::ErrorKind::UnexpectedEof, "incomplete JSON input"))
    }
}

fn run_assist_p2p() -> Result<(), String> {
    let secret_b64 = assist_p2p::random_secret_b64();
    let (peer_tx, peer_rx) = tokio::sync::oneshot::channel::<assist_p2p::PeerOffer>();
    let (offer_tx, offer_rx) = mpsc::channel::<Result<assist_p2p::LocalOffer, String>>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<assist_p2p::AssistP2pReady, String>>();

    let mut handle = assist_p2p::start_source_session(
        secret_b64,
        peer_rx,
        move |res| {
            let _ = offer_tx.send(res);
        },
        move |res| {
            let _ = ready_tx.send(res);
        },
    )?;

    let offer = offer_rx
        .recv_timeout(Duration::from_secs(6))
        .map_err(|_| "timed out gathering local P2P candidates".to_string())??;
    let offer_json = serde_json::json!({
        "type": "offer",
        "candidates": offer.candidates,
        "fingerprint": offer.fingerprint,
        "secret": offer.secret,
    });
    println!("{offer_json}");
    let _ = io::stdout().flush();

    let mut stdin = io::BufReader::new(io::stdin());
    let mut line = String::new();
    let n = stdin
        .read_line(&mut line)
        .map_err(|e| format!("read peer offer from stdin: {e}"))?;
    if n == 0 {
        return Err("stdin closed before peer offer".into());
    }
    let peer_offer: assist_p2p::PeerOffer =
        serde_json::from_str(line.trim()).map_err(|e| format!("parse peer offer: {e}"))?;
    let _ = peer_tx.send(peer_offer);

    let ready = ready_rx
        .recv_timeout(Duration::from_secs(12))
        .map_err(|_| "P2P tunnel establishment timed out".to_string())??;
    let ready_json = serde_json::json!({
        "type": "ready",
        "localPort": ready.local_port,
        "peer": ready.peer,
    });
    println!("{ready_json}");
    let _ = io::stdout().flush();

    // Keep running until parent closes stdin.
    let mut sink = [0u8; 256];
    while matches!(stdin.read(&mut sink), Ok(k) if k > 0) {}
    handle.stop();
    Ok(())
}

fn run_qos_probe(sub: &[String]) -> Result<(), String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("build tokio runtime for qos-probe: {e}"))?;

    match sub.first().map(String::as_str) {
        Some("server") => {
            let mut bind = "0.0.0.0:7444".to_string();
            let mut i = 1;
            while i < sub.len() {
                if sub[i] == "--bind" && i + 1 < sub.len() {
                    bind = sub[i + 1].clone();
                    i += 2;
                } else {
                    return Err(format!("unknown qos-probe server argument: {}", sub[i]));
                }
            }
            let addr: std::net::SocketAddr = bind
                .parse()
                .map_err(|e| format!("invalid --bind address {bind}: {e}"))?;
            rt.block_on(qos_probe::run_probe_server(addr))
        }
        Some("client") => {
            let mut target: Option<String> = None;
            let mut cfg = qos_probe::QosProbeConfig::default();
            let mut i = 1;
            while i < sub.len() {
                match sub[i].as_str() {
                    "--target" if i + 1 < sub.len() => {
                        target = Some(sub[i + 1].clone());
                        i += 2;
                    }
                    "--steps" if i + 1 < sub.len() => {
                        let parsed: Result<Vec<f64>, _> = sub[i + 1]
                            .split(',')
                            .map(|s| s.trim().parse::<f64>())
                            .collect();
                        cfg.steps_mbps = parsed
                            .map_err(|e| format!("invalid --steps value: {e}"))?;
                        i += 2;
                    }
                    "--payload" if i + 1 < sub.len() => {
                        cfg.payload_bytes = sub[i + 1]
                            .parse()
                            .map_err(|e| format!("invalid --payload value: {e}"))?;
                        i += 2;
                    }
                    "--step-ms" if i + 1 < sub.len() => {
                        cfg.step_duration_ms = sub[i + 1]
                            .parse()
                            .map_err(|e| format!("invalid --step-ms value: {e}"))?;
                        i += 2;
                    }
                    other => {
                        return Err(format!("unknown qos-probe client argument: {other}"));
                    }
                }
            }
            let target_str = target.ok_or_else(|| {
                "usage: piulink-direct qos-probe client --target HOST:PORT [--steps 2,5,10,20] [--payload 1000] [--step-ms 2000]".to_string()
            })?;
            let addr: std::net::SocketAddr = target_str
                .parse()
                .map_err(|e| format!("invalid --target address {target_str}: {e}"))?;
            let report = rt.block_on(qos_probe::run_probe_client(addr, cfg))?;
            let mut out = serde_json::to_vec(&report).map_err(|e| e.to_string())?;
            out.push(b'\n');
            io::stdout().write_all(&out).map_err(|e| e.to_string())?;
            io::stdout().flush().map_err(|e| e.to_string())?;
            Ok(())
        }
        _ => Err(
            "usage: piulink-direct qos-probe server [--bind 0.0.0.0:7444] | piulink-direct qos-probe client --target HOST:PORT [--steps 2,5,10,20] [--payload 1000] [--step-ms 2000]".into(),
        ),
    }
}

#[test]
fn ready_event_keeps_file_fields_and_reports_actual_source_binding() {
    let mut event = Event {
        kind: "ready",
        reason: None,
        message: None,
        peer: None,
        file_transfer_port: 53001,
        listen_host: Some("127.7.8.9"),
        companion_port: 53002,
        reverse_file_transfer: true,
        stats: None,
    };
    let ready = serde_json::to_value(&event).unwrap();
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["listenHost"], "127.7.8.9");
    assert_eq!(ready["companionPort"], 53002);
    assert_eq!(ready["fileTransferPort"], 53001);
    assert_eq!(ready["reverseFileTransfer"], true);
    event.listen_host = None;
    event.companion_port = 0;
    let host = serde_json::to_value(&event).unwrap();
    assert!(host.get("listenHost").is_none());
    assert!(host.get("companionPort").is_none());
    assert_eq!(host["fileTransferPort"], 53001);
}
