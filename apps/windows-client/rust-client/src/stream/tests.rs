use super::*;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    sync::Arc,
};
use uuid::Uuid;

const HOST_ID: &str = "1702924a-13f1-48c0-82a7-8b204a181693";
const DISPLAY_ID: &str = "dbff70b4-7c55-4310-b81c-74257b1352c2";
const RTSP: &str = "rtspenc://advertised.invalid:48010";

#[test]
fn reconnect_requires_the_original_host_id_and_pinned_certificate() {
    let address = "127.0.0.1:47989".parse().unwrap();
    let (original, _) = crate::native_session::paired_fixture(address, HOST_ID);
    let (same_id_new_key, _) = crate::native_session::paired_fixture(address, HOST_ID);
    let (different_host, _) = crate::native_session::paired_fixture(address, DISPLAY_ID);
    let expected = RecoveryPeer::from_host(&original);

    assert_eq!(expected.verify(&original), Ok(()));
    assert_eq!(
        expected.verify(&same_id_new_key).unwrap_err(),
        "主机配对证书已更改，请手动重新连接。"
    );
    assert_eq!(
        expected.verify(&different_host).unwrap_err(),
        "保存的线路指向其他主机，已停止自动重连。"
    );
}

#[test]
fn private_display_lease_and_native_game_stream_launch_use_one_pinned_session() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let peer = listener.local_addr().unwrap();
    let (host, tls) = crate::native_session::paired_fixture(peer, HOST_ID);
    let server = thread::spawn(move || {
        let mut lease = None;
        for phase in 0..7 {
            match phase {
                0 => response(&listener, &tls, |method, url, _| {
                    assert_eq!((method, url), ("GET", "/v1/displays"));
                    (
                        200,
                        json!({
                            "displays": [{ "deviceId": DISPLAY_ID, "name": "虚拟屏幕", "captureIndex": 0,
                                "isPrimary": false, "isVirtual": true, "modes": [{ "width": 1280, "height": 720, "fps": 60 }] }],
                            "virtualResolutions": [{ "width": 1280, "height": 720 }],
                            "virtualRefreshRates": [60],
                            "supportsSessionDisplays": true,
                        }).to_string(),
                    )
                }),
                1 => response(&listener, &tls, |method, url, body| {
                    assert_eq!((method, url), ("POST", "/v1/displays/select"));
                    let body: Value = serde_json::from_slice(body).unwrap();
                    assert_eq!(body["exclusive"], true);
                    assert_eq!(body["deviceId"], DISPLAY_ID);
                    assert_eq!(body["width"], 1280);
                    assert_eq!(body["height"], 720);
                    assert_eq!(body["fps"], 60);
                    assert_eq!(body["accessPermit"], "mock-permit");
                    let id = body["requestId"].as_str().unwrap();
                    assert!(Uuid::parse_str(id).is_ok());
                    lease = Some(id.to_owned());
                    (200, json!({"status":"ready"}).to_string())
                }),
                2 => response(&listener, &tls, |method, url, _| {
                    assert_eq!(method, "GET");
                    assert!(url.starts_with("/applist?uniqueid="));
                    (200, "<root status_code=\"200\"><App><ID>7</ID><AppTitle>Desktop</AppTitle></App></root>".into())
                }),
                3 => response(&listener, &tls, |method, url, _| {
                    assert_eq!(method, "GET");
                    assert!(url.starts_with("/serverinfo?uniqueid="));
                    (200, format!("<root status_code=\"200\"><uniqueid>{HOST_ID}</uniqueid><PairStatus>1</PairStatus><currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state><appversion>7.1.431.-1</appversion><ServerCodecModeSupport>255</ServerCodecModeSupport></root>"))
                }),
                4 => response(&listener, &tls, |method, url, _| {
                    assert_eq!(method, "GET");
                    assert!(url.starts_with("/launch?uniqueid="));
                    let args: std::collections::BTreeMap<_, _> = url
                        .split_once('?')
                        .unwrap()
                        .1
                        .split('&')
                        .map(|field| field.split_once('=').unwrap())
                        .collect();
                    assert_eq!(args["mode"], "1280x720x60");
                    assert_eq!(args["appid"], "7");
                    assert_eq!(args["piulinkPrepared"], lease.as_deref().unwrap());
                    assert_eq!(args["rikey"].len(), 32);
                    assert!(args["rikey"].bytes().all(|byte| byte.is_ascii_hexdigit()));
                    assert!(args["rikeyid"].parse::<i32>().is_ok());
                    assert_eq!(args["surroundAudioInfo"], "196610");
                    (200, format!("<root status_code=\"200\"><gamesession>1</gamesession><sessionUrl0>{RTSP}</sessionUrl0></root>"))
                }),
                5 => response(&listener, &tls, |method, url, body| {
                    assert_eq!((method, url), ("POST", "/v1/displays/input-status"));
                    let body: Value = serde_json::from_slice(body).unwrap();
                    assert_eq!(body["sessionId"], lease.as_deref().unwrap());
                    assert_eq!(body["action"], "virtualMicrophoneUse");
                    (200, "{\"active\":true}".into())
                }),
                6 => response(&listener, &tls, |method, url, body| {
                    assert_eq!((method, url), ("POST", "/v1/displays/lease"));
                    let body: Value = serde_json::from_slice(body).unwrap();
                    assert_eq!(body["requestId"], lease.as_deref().unwrap());
                    assert_eq!(body["action"], "abort");
                    (200, "{}".into())
                }),
                _ => unreachable!(),
            }
        }
    });
    let cancel = AtomicBool::new(false);
    let profile = StreamSettings::default();
    let mode = Mode::parse(&profile).unwrap();
    let inventory = Inventory::read(
        &host,
        peer.port(),
        Instant::now() + Duration::from_secs(3),
        &cancel,
    )
    .unwrap();
    let lease = Lease::prepare(
        &host,
        peer.port(),
        &inventory,
        None,
        mode,
        &profile,
        true,
        Some("mock-permit"),
        &cancel,
    )
    .unwrap();
    let prompts = PromptBridge {
        send: &|_, _| panic!("unexpected user input"),
        sequence: AtomicU64::new(1),
    };
    let launched = launch::negotiate(
        &lease,
        "localhost",
        "Desktop",
        &profile,
        mode,
        "Desktop",
        &prompts,
        &cancel,
    )
    .unwrap();
    assert_eq!(launched.rtsp_url, RTSP);
    assert_eq!(launched.peer_address, peer.ip().to_string());
    assert_eq!(launched.display_id, DISPLAY_ID);
    assert!(launched.exclusive_display);
    drop(launched);
    let confirmed = AtomicBool::new(false);
    thread::scope(|scope| {
        let (updates, states) = mpsc::channel();
        scope.spawn(|| microphone::demand::poll(&lease, updates, &confirmed, &cancel));
        let state = states.recv_timeout(Duration::from_secs(4));
        let active = confirmed.load(Ordering::Acquire);
        cancel.store(true, Ordering::Release);
        assert_eq!(state, Ok(Some(true)));
        assert!(active);
    });
    assert!(!confirmed.load(Ordering::Acquire));
    lease.finish().unwrap();
    server.join().unwrap();
}

#[test]
fn an_unconfirmed_prepare_is_released_using_the_same_request_id() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let (host, tls) = crate::native_session::paired_fixture(addr, HOST_ID);
    let server = thread::spawn(move || {
        let mut id = None;
        response(&listener, &tls, |method, url, _| {
            assert_eq!((method, url), ("GET", "/v1/displays"));
            (200, json!({
                "displays": [{ "deviceId":DISPLAY_ID, "name":"屏幕", "captureIndex":0, "isPrimary":true,"isVirtual":false }],
                "virtualResolutions":[],"virtualRefreshRates":[],
            }).to_string())
        });
        response(&listener, &tls, |method, url, body| {
            assert_eq!((method, url), ("POST", "/v1/displays/select"));
            let body: Value = serde_json::from_slice(body).unwrap();
            assert_eq!(body["exclusive"], false);
            assert!(body.get("width").is_none());
            id = body["requestId"].as_str().map(str::to_owned);
            assert!(id.is_some());
            (200, "{}".into())
        });
        response(&listener, &tls, |method, url, body| {
            assert_eq!((method, url), ("POST", "/v1/displays/lease"));
            let body: Value = serde_json::from_slice(body).unwrap();
            assert_eq!(body["requestId"].as_str(), id.as_deref());
            assert_eq!(body["action"], "abort");
            (200, "{}".into())
        });
    });
    let inventory = Inventory::read(
        &host,
        addr.port(),
        Instant::now() + Duration::from_secs(3),
        &AtomicBool::new(false),
    )
    .unwrap();
    let profile = StreamSettings::default();
    let cancel = AtomicBool::new(false);
    assert!(Lease::prepare(
        &host,
        addr.port(),
        &inventory,
        None,
        Mode::parse(&profile).unwrap(),
        &profile,
        false,
        None,
        &cancel
    )
    .is_err());
    server.join().unwrap();
}

fn response(
    listener: &TcpListener,
    tls: &Arc<ServerConfig>,
    determine: impl FnOnce(&str, &str, &[u8]) -> (u16, String),
) {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(20))
            }
            Err(error) => panic!("fixture listener failed: {error}"),
        }
    };
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let stream = StreamOwned::new(ServerConnection::new(tls.clone()).unwrap(), socket);
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let mut tokens = line.split_ascii_whitespace();
    let method = tokens.next().unwrap().to_owned();
    let url = tokens.next().unwrap().to_owned();
    let mut length = 0;
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length: ") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let (status, body) = determine(&method, &url, &body);
    let stream = reader.get_mut();
    write!(
        stream,
        "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    stream.flush().unwrap();
}
