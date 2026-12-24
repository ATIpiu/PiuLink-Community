use super::directory::Kind;
use super::protocol::{
    encode_header, encode_payload_header, read_header, require_token, Authorization, BindRequest,
};
use super::receiver::ReceiverWorker;
use super::transport::{configure_socket, listen, receive_file, send_file, TransferTiming};
use super::*;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::{
    env,
    fs::{self, File},
    io::{self, BufRead, BufReader, Cursor, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const DEVICE: &str = "windows-test";
const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ROTATED_TOKEN: &str = "abcd0123456789efabcd0123456789ef";
const FIXTURE_HOST: &str = "a3bb47a2-464f-42fe-9dba-f48db4cf151b";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        Self(env::temp_dir().join(format!("piulink-files-paired-{}", uuid::Uuid::new_v4())))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn accept_tls_fixture(
    listener: &TcpListener,
    config: Arc<ServerConfig>,
) -> StreamOwned<ServerConnection, TcpStream> {
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    let socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(10))
            }
            Err(error) => panic!("bind fixture accept: {error}"),
        }
    };
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    socket
        .set_write_timeout(Some(Duration::from_secs(4)))
        .unwrap();
    StreamOwned::new(ServerConnection::new(config).unwrap(), socket)
}

fn read_bind_request(
    listener: &TcpListener,
    config: Arc<ServerConfig>,
) -> (StreamOwned<ServerConnection, TcpStream>, serde_json::Value) {
    let mut reader = BufReader::new(accept_tls_fixture(listener, config));
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line, "POST /v1/transfer/pair HTTP/1.1\r\n");
    let mut length = None;
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("Content-Length") {
                length = Some(value.trim().parse::<usize>().unwrap());
            }
        }
    }
    let mut request = vec![0; length.unwrap()];
    reader.read_exact(&mut request).unwrap();
    (
        reader.into_inner(),
        serde_json::from_slice(&request).unwrap(),
    )
}

fn reply_to_bind(mut stream: impl Write, reply: serde_json::Value) {
    let reply = reply.to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    )
    .unwrap();
    stream.flush().unwrap();
}

#[test]
fn file_session_binds_with_paired_tls_and_receives_an_on_disk_save_ack() {
    let scratch = Scratch::new();
    let inbox = scratch.0.join("inbox");
    fs::create_dir_all(&inbox).unwrap();
    let name = "验证 文件.bin";
    let input = scratch.0.join(name);
    let bytes = (0..170_119)
        .map(|i| ((i * 313 + 11) % 251) as u8)
        .collect::<Vec<_>>();
    fs::write(&input, &bytes).unwrap();

    let authorization = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let receiver = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let auth_addr = authorization.local_addr().unwrap();
    let receiver_port = receiver.local_addr().unwrap().port();
    let (peer, server) = crate::native_session::paired_fixture(auth_addr, FIXTURE_HOST);
    let client = FileSession::from_paired(peer, None).unwrap();
    let expected_id = client.device_id.clone();
    let destination = inbox.clone();
    let fixture = thread::spawn(move || {
        let (bind, request) = read_bind_request(&authorization, server.clone());
        assert_eq!(request["deviceId"], &*expected_id);
        assert_eq!(request["refreshOnly"], true);
        assert_eq!(request["transport"], "tls-v2");
        assert!(request.get("receiverPort").is_none());
        reply_to_bind(
            bind,
            serde_json::json!({"token":TOKEN,"port":receiver_port,"transport":"tls-v2"}),
        );
        let file_stream = accept_tls_fixture(&receiver, server);
        configure_socket(&file_stream.sock).unwrap();
        let stopped = AtomicBool::new(false);
        let timing = TransferTiming::new(
            &stopped,
            Duration::from_secs(4),
            Some(Duration::from_secs(8)),
        );
        let mut stream = StreamOwned::new(file_stream.conn, timing.wrap(file_stream.sock));
        receive_file(
            &mut stream,
            &destination,
            &expected_id,
            |wire| require_token(wire, TOKEN),
            &timing,
            |path| {
                assert_eq!(path, destination.join(name));
            },
        )
        .unwrap();
    });
    let live = AtomicBool::new(false);
    let mut final_event = None;
    client
        .send(&[input], &live, |event| {
            final_event = Some(event)
        })
        .unwrap();
    fixture.join().unwrap();
    let result = final_event.unwrap();
    assert!(result.saved);
    assert!(!result.is_directory);
    assert_eq!(result.bytes_sent, bytes.len() as u64);
    assert_eq!(fs::read(inbox.join(name)).unwrap(), bytes);
}

#[test]
fn negotiated_directory_upload_preserves_hierarchy_and_commits_before_the_save_ack() {
    let scratch = Scratch::new();
    let source = scratch.0.join("共享项目");
    let inbox = scratch.0.join("inbox");
    fs::create_dir_all(source.join("资料/空目录")).unwrap();
    fs::create_dir(source.join("另外")).unwrap();
    fs::create_dir_all(inbox.join("共享项目")).unwrap();
    fs::write(inbox.join("共享项目/原文件"), b"retain").unwrap();
    let content: Vec<_> = (0..170_119).map(|i| (i % 251) as u8).collect();
    fs::write(source.join("资料/同名.bin"), &content).unwrap();
    fs::write(source.join("另外/同名.bin"), b"second").unwrap();
    let companion = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let receiver = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = companion.local_addr().unwrap();
    let transfer_port = receiver.local_addr().unwrap().port();
    let (peer, server) = crate::native_session::paired_fixture(address, FIXTURE_HOST);
    let session = FileSession::from_paired(peer, None).unwrap();
    let device = session.device_id.clone();
    let destination = inbox.clone();
    let host = thread::spawn(move || {
        let (bind, request) = read_bind_request(&companion, server.clone());
        assert!(request.get("directoryV1").is_none());
        reply_to_bind(
            bind,
            serde_json::json!({
                "token":TOKEN, "port":transfer_port, "transport":"tls-v2", "directoryV1":true
            }),
        );
        let stream = accept_tls_fixture(&receiver, server);
        configure_socket(&stream.sock).unwrap();
        let stopped = AtomicBool::new(false);
        let timing = TransferTiming::new(&stopped, TRANSFER_IDLE, Some(Duration::from_secs(8)));
        let stream = StreamOwned::new(stream.conn, timing.wrap(stream.sock));
        receive_file(
            stream,
            &destination,
            &device,
            |wire| require_token(wire, TOKEN),
            &timing,
            |path| {
                assert_ne!(path, destination.join("共享项目"));
                assert_eq!(fs::read(path.join("资料/同名.bin")).unwrap(), content);
                assert_eq!(fs::read(path.join("另外/同名.bin")).unwrap(), b"second");
                assert!(path.join("资料/空目录").is_dir());
            },
        )
        .unwrap();
    });
    let stopped = AtomicBool::new(false);
    let mut events = Vec::new();
    session
        .send_via(address.port(), &[source], &stopped, |event| {
            events.push(event)
        })
        .unwrap();
    host.join().unwrap();
    assert!(events.iter().all(|event| event.is_directory));
    assert_eq!(events.first().unwrap().size, 0);
    assert!(events.last().unwrap().saved);
    assert_eq!(
        events.last().unwrap().bytes_sent,
        events.last().unwrap().size
    );
    assert_eq!(fs::read(inbox.join("共享项目/原文件")).unwrap(), b"retain");
    assert_eq!(fs::read_dir(inbox).unwrap().count(), 2);
}

#[test]
fn legacy_host_rejects_mixed_selection_without_uploading_any_part() {
    let scratch = Scratch::new();
    let folder = scratch.0.join("dir");
    fs::create_dir_all(&folder).unwrap();
    let file = scratch.0.join("plain.txt");
    fs::write(&file, b"legacy").unwrap();
    let companion = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let receiver = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    receiver.set_nonblocking(true).unwrap();
    let address = companion.local_addr().unwrap();
    let port = receiver.local_addr().unwrap().port();
    let (peer, server) = crate::native_session::paired_fixture(address, FIXTURE_HOST);
    let session = FileSession::from_paired(peer, None).unwrap();
    let host = thread::spawn(move || {
        let (bind, _) = read_bind_request(&companion, server);
        reply_to_bind(
            bind,
            serde_json::json!({"token":TOKEN,"port":port,"transport":"tls-v2"}),
        );
    });
    let result = session.send_via(
        address.port(),
        &[file, folder],
        &AtomicBool::new(false),
        |_| panic!("legacy Host must not receive any part of a mixed transfer"),
    );
    host.join().unwrap();
    assert!(result.unwrap_err().contains("尚不支持整目录传输"));
    assert_eq!(
        receiver.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn active_receiver_recovers_the_rotated_token_from_its_paired_host() {
    let scratch = Scratch::new();
    let inbox = scratch.0.join("inbox");
    fs::create_dir_all(&inbox).unwrap();
    let listener = listen(Ipv4Addr::LOCALHOST.into(), 0).unwrap();
    let receiver = listener.local_addr().unwrap();
    let companion = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = companion.local_addr().unwrap();
    let (peer, outgoing_tls, [incoming_tls, unrelated_tls]) =
        crate::native_session::paired_fixture_bidirectional(address, FIXTURE_HOST);
    let session = FileSession::from_paired(peer, None).unwrap();
    let device = session.device_id.clone();
    let expected_id = device.clone();
    let tls = session.host.server_config().unwrap();
    let (bind_report, bind_events) = std::sync::mpsc::channel();
    let companion = thread::spawn(move || {
        for token in [TOKEN, ROTATED_TOKEN, ROTATED_TOKEN, ROTATED_TOKEN] {
            let (stream, request) = read_bind_request(&companion, Arc::clone(&outgoing_tls));
            assert_eq!(request["deviceId"], &*expected_id);
            assert_eq!(request["refreshOnly"], true);
            assert_eq!(request["transport"], "tls-v2");
            assert_eq!(request["receiverPort"], DESKTOP_PORT);
            assert_eq!(request["directoryV1"], true);
            bind_report.send(()).unwrap();
            reply_to_bind(
                stream,
                serde_json::json!({
                    "token": token, "port": STANDARD_PORT, "transport": "tls-v2",
                    "receiverPort": DESKTOP_PORT
                }),
            );
        }
    });
    let stopped = Arc::new(AtomicBool::new(false));
    let token = session
        .bind_receiver(address.port(), DESKTOP_PORT, &stopped)
        .unwrap();
    assert_eq!(&*token, TOKEN);
    bind_events.recv_timeout(Duration::from_secs(1)).unwrap();
    let (saved, callbacks) = std::sync::mpsc::channel();
    let slot_gate = Arc::new((Mutex::new(0usize), std::sync::Condvar::new()));
    let worker = ReceiverWorker {
        tls,
        stopping: stopped.clone(),
        slot_gate: slot_gate.clone(),
        inbox: inbox.clone(),
        session,
        companion_port: address.port(),
        port: DESKTOP_PORT,
        token: Mutex::new(token),
        saved: move |path| saved.send(path).unwrap(),
        on_error: |_| {},
    };
    let _receiver = FileReceiver {
        port: receiver.port(),
        stopping: stopped,
        slot_gate,
        listener: Some(thread::spawn(move || worker.listen(listener))),
    };

    let bytes = (0..170_119).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    let send = |config: &Arc<rustls::ClientConfig>,
                device: &str,
                token: &str,
                name: &str,
                send_payload: bool| {
        let socket = TcpStream::connect_timeout(&receiver, Duration::from_secs(2))?;
        socket.set_read_timeout(Some(Duration::from_secs(4)))?;
        socket.set_write_timeout(Some(Duration::from_secs(4)))?;
        let tls =
            rustls::ClientConnection::new(config.clone(), "localhost".try_into().unwrap())
                .map_err(io::Error::other)?;
        let mut stream = StreamOwned::new(tls, socket);
        let header = encode_header(device, token, name, bytes.len() as u64).unwrap();
        stream.write_all(&header)?;
        if send_payload {
            stream.write_all(&bytes)?;
        }
        stream.flush()?;
        let mut ack = [0];
        stream.read_exact(&mut ack)?;
        Ok::<_, io::Error>(ack[0])
    };
    let name = "轮转后的授权.bin";
    assert!(send(&unrelated_tls, &device, ROTATED_TOKEN, name, false).is_err());
    assert_eq!(
        send(&incoming_tls, DEVICE, ROTATED_TOKEN, name, false).unwrap(),
        0
    );
    assert!(bind_events.try_recv().is_err());
    assert_eq!(fs::read_dir(&inbox).unwrap().count(), 0);

    assert_eq!(
        send(&incoming_tls, &device, ROTATED_TOKEN, name, true).unwrap(),
        1
    );
    bind_events.recv_timeout(Duration::from_secs(1)).unwrap();
    let path = callbacks.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(path, inbox.join(name));
    assert_eq!(fs::read(&path).unwrap(), bytes);

    assert_eq!(
        send(&incoming_tls, &device, ROTATED_TOKEN, name, true).unwrap(),
        1
    );
    assert_eq!(
        callbacks.recv_timeout(Duration::from_secs(1)).unwrap(),
        path
    );
    assert!(bind_events.try_recv().is_err());

    let wrong = "not-the-authorized-token-0123456789";
    assert_eq!(
        send(&incoming_tls, &device, wrong, "invalid.bin", false).unwrap(),
        0
    );
    bind_events.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(
        send(&incoming_tls, &device, TOKEN, "stale.bin", false).unwrap(),
        0
    );
    bind_events.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(callbacks.try_recv().is_err());
    assert_eq!(fs::read_dir(&inbox).unwrap().count(), 1);
    let source = scratch.0.join("outgoing");
    fs::create_dir_all(source.join("子目录/空")).unwrap();
    fs::write(source.join("子目录/反向.bin"), b"from Host").unwrap();
    let payload = scratch.0.join("directory.payload");
    let size = piulink_file_transfer::pack_directory(&source, &payload, || true).unwrap();
    let header = encode_payload_header(
        &device,
        ROTATED_TOKEN,
        "主机发来的目录",
        size,
        Kind::Directory,
    )
    .unwrap();
    let socket = TcpStream::connect_timeout(&receiver, Duration::from_secs(2)).unwrap();
    configure_socket(&socket).unwrap();
    let tls =
        rustls::ClientConnection::new(incoming_tls, "localhost".try_into().unwrap()).unwrap();
    let active = AtomicBool::new(false);
    let timing = TransferTiming::new(&active, Duration::from_secs(5), None);
    send_file(
        StreamOwned::new(tls, timing.wrap(socket)),
        &mut File::open(payload).unwrap(),
        &header,
        size,
        &timing,
        |_, _| {},
    )
    .unwrap();
    let directory = callbacks.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(directory.join("子目录/空").is_dir());
    assert_eq!(
        fs::read(directory.join("子目录/反向.bin")).unwrap(),
        b"from Host"
    );
    assert!(bind_events.try_recv().is_err());
    companion.join().unwrap();
}

#[test]
fn file_session_waiting_for_host_authorization_can_be_cancelled() {
    let endpoint = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = endpoint.local_addr().unwrap();
    let (peer, tls) = crate::native_session::paired_fixture(address, FIXTURE_HOST);
    let session = FileSession::from_paired(peer, None).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let running = Arc::clone(&cancel);
    let (done, ended) = std::sync::mpsc::channel();
    let sender = thread::spawn(move || {
        let result = session.send_via(
            address.port(),
            &[PathBuf::from("unused-fixture.bin")],
            &running,
            |_| panic!("cancelled before opening a file"),
        );
        done.send(result).unwrap();
    });
    let (held, _) = read_bind_request(&endpoint, tls);
    cancel.store(true, Ordering::Release);
    // Keep the Host connection open so a quick return proves cancellation, not EOF.
    let result = ended.recv_timeout(Duration::from_secs(2));
    drop(held);
    sender.join().unwrap();
    assert_eq!(result.unwrap(), Err("文件传输已取消。".into()));
}

#[derive(Default)]
struct MemoryConnection {
    read: Cursor<Vec<u8>>,
    written: Vec<u8>,
}

impl Read for MemoryConnection {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.read.read(bytes)
    }
}

impl Write for MemoryConnection {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.written.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn negotiates_legacy_and_desktop_ports_and_requires_tls_v2() {
    let reply = |receiver| {
        serde_json::to_vec(&serde_json::json!({
            "token": TOKEN, "port": 48012, "transport": "tls-v2", "receiverPort": receiver
        }))
        .unwrap()
    };
    assert_eq!(
        Authorization::from_reply(&reply(None)).unwrap().port,
        STANDARD_PORT
    );
    assert_eq!(
        Authorization::from_reply(&reply(Some(DESKTOP_PORT)))
            .unwrap()
            .receiver_port,
        Some(DESKTOP_PORT)
    );
    assert!(Authorization::from_reply(&reply(Some(22))).is_err());
    assert!(
        Authorization::from_reply(br#"{"token":"123","port":48012,"transport":"tcp"}"#)
            .is_err()
    );

    let request = BindRequest {
        device_id: DEVICE,
        device_name: "桌面电脑",
        refresh_only: true,
        transport: TRANSFER_MODE,
        receiver_port: None,
        directory_v1: None,
    };
    let json = serde_json::to_value(request).unwrap();
    assert_eq!(json.get("deviceName").unwrap(), "桌面电脑");
    assert_eq!(json.get("refreshOnly").unwrap(), true);
    assert!(json.get("receiverPort").is_none());
    assert!(json.get("directoryV1").is_none());
}

#[test]
fn upload_requires_a_saved_ack_and_writes_the_android_compatible_frame() {
    let stopped = AtomicBool::new(false);
    let timing = TransferTiming::new(&stopped, TRANSFER_IDLE, None);
    let body = b"payload";
    let header = encode_header(DEVICE, TOKEN, "共享.txt", body.len() as u64).unwrap();
    for ack in [vec![1], vec![0], vec![]] {
        let mut connection = MemoryConnection {
            read: Cursor::new(ack.clone()),
            ..Default::default()
        };
        let mut events = Vec::new();
        let completed = send_file(
            &mut connection,
            &mut body.as_slice(),
            &header,
            body.len() as u64,
            &timing,
            |sent, saved| events.push((sent, saved)),
        )
        .is_ok();
        assert_eq!(completed, ack == [1]);
        assert_eq!(events.last(), Some(&(body.len() as u64, ack == [1])));
        let mut frame = connection.written.as_slice();
        assert_eq!(&frame[..8], b"PIULINK1");
        assert_eq!(
            read_header(&mut frame, DEVICE, |wire| require_token(wire, TOKEN)).unwrap(),
            ("共享.txt".to_owned(), 7, Kind::File)
        );
        assert_eq!(frame, body);
    }
    stopped.store(true, Ordering::Release);
    let result = send_file(
        MemoryConnection::default(),
        &mut body.as_slice(),
        &header,
        body.len() as u64,
        &timing,
        |_, _| panic!("cancelled transfer sent progress"),
    );
    assert_eq!(result.unwrap_err(), "文件传输已取消。");
}

#[test]
fn cancel_while_waiting_for_ack_reports_unknown_save_state_instead_of_cancelled() {
    struct CancelOnAckRead<'a> {
        stopped: &'a AtomicBool,
        written: Vec<u8>,
    }
    impl Read for CancelOnAckRead<'_> {
        fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
            self.stopped.store(true, Ordering::Release);
            Err(io::ErrorKind::WouldBlock.into())
        }
    }
    impl Write for CancelOnAckRead<'_> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let stopped = AtomicBool::new(false);
    let timing = TransferTiming::new(&stopped, TRANSFER_IDLE, None);
    let body = b"complete-payload";
    let header = encode_header(DEVICE, TOKEN, "已发完待确认.txt", body.len() as u64).unwrap();
    let stream = CancelOnAckRead {
        stopped: &stopped,
        written: Vec::new(),
    };
    let mut events = Vec::new();
    let err = send_file(
        timing.wrap(stream),
        &mut body.as_slice(),
        &header,
        body.len() as u64,
        &timing,
        |sent, saved| events.push((sent, saved)),
    )
    .unwrap_err();
    assert_ne!(err, "文件传输已取消。");
    assert!(err.contains("保存结果未知"));
    assert!(err.contains("远端下载目录"));
    assert_eq!(events.last(), Some(&(body.len() as u64, false)));
}

#[test]
fn batch_cancel_during_second_file_ack_wait_preserves_confirmed_count_and_outcome() {
    let scratch = Scratch::new();
    let inbox = scratch.0.join("inbox");
    fs::create_dir_all(&inbox).unwrap();
    let file1 = scratch.0.join("first.txt");
    let file2 = scratch.0.join("second.txt");
    fs::write(&file1, b"first-body").unwrap();
    fs::write(&file2, b"second-body").unwrap();

    let authorization = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let receiver = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let auth_addr = authorization.local_addr().unwrap();
    let receiver_port = receiver.local_addr().unwrap().port();
    let (peer, server) = crate::native_session::paired_fixture(auth_addr, FIXTURE_HOST);
    let client = FileSession::from_paired(peer, None).unwrap();
    let expected_id = client.device_id.clone();
    let destination = inbox.clone();
    let (second_payload_received_tx, second_payload_received_rx) = std::sync::mpsc::channel();
    let (release_host_tx, release_host_rx) = std::sync::mpsc::channel();

    let host = thread::spawn(move || {
        let (bind, _) = read_bind_request(&authorization, server.clone());
        reply_to_bind(
            bind,
            serde_json::json!({"token":TOKEN,"port":receiver_port,"transport":"tls-v2"}),
        );

        // First file: receive and ACK normally.
        let file1_stream = accept_tls_fixture(&receiver, server.clone());
        configure_socket(&file1_stream.sock).unwrap();
        let stopped = AtomicBool::new(false);
        let timing = TransferTiming::new(&stopped, Duration::from_secs(4), Some(Duration::from_secs(8)));
        let mut stream1 = StreamOwned::new(file1_stream.conn, timing.wrap(file1_stream.sock));
        receive_file(
            &mut stream1,
            &destination,
            &expected_id,
            |wire| require_token(wire, TOKEN),
            &timing,
            |_| {},
        )
        .unwrap();

        // Second file: read header + full payload, then hold before sending ACK.
        let mut stream2 = accept_tls_fixture(&receiver, server);
        let (name, size, _kind) =
            read_header(&mut stream2, &expected_id, |wire| require_token(wire, TOKEN)).unwrap();
        assert_eq!(name, "second.txt");
        let mut payload = vec![0u8; size as usize];
        stream2.read_exact(&mut payload).unwrap();
        assert_eq!(payload, b"second-body");
        second_payload_received_tx.send(()).unwrap();
        let _ = release_host_rx.recv_timeout(Duration::from_secs(5));
        drop(stream2);
    });

    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = Arc::clone(&cancel);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let sender = thread::spawn(move || {
        let res = client.send_via(auth_addr.port(), &[file1, file2], &cancel_worker, |_| {});
        done_tx.send(res).unwrap();
    });

    second_payload_received_rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap();
    cancel.store(true, Ordering::Release);
    let err = done_rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap_err();
    let _ = release_host_tx.send(());
    sender.join().unwrap();
    host.join().unwrap();

    assert!(err.contains("已确认保存 1/2 项"), "unexpected err: {err}");
    assert!(err.contains("first.txt"), "unexpected err: {err}");
    assert!(err.contains("second.txt"), "unexpected err: {err}");
    assert!(err.contains("保存结果未知"), "unexpected err: {err}");
    assert_eq!(fs::read(inbox.join("first.txt")).unwrap(), b"first-body");
}

#[test]
fn interrupted_or_malformed_directory_never_leaves_a_visible_or_temporary_tree() {
    let scratch = Scratch::new();
    fs::create_dir_all(&scratch.0).unwrap();
    let stopped = AtomicBool::new(false);
    for (size, body) in [(40, b"incomplete".as_slice()), (8, b"bad-data".as_slice())] {
        let header =
            encode_payload_header(DEVICE, TOKEN, "项目", size, Kind::Directory).unwrap();
        let mut bytes = header.to_vec();
        bytes.extend_from_slice(body);
        let mut stream = MemoryConnection {
            read: Cursor::new(bytes),
            ..Default::default()
        };
        let timing = TransferTiming::new(&stopped, TRANSFER_IDLE, None);
        let result = receive_file(
            &mut stream,
            &scratch.0,
            DEVICE,
            |wire| require_token(wire, TOKEN),
            &timing,
            |_| panic!("an invalid directory must not be announced"),
        );
        assert!(result.is_err());
        assert_eq!(stream.written, [0]);
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 0);
    }
}

#[test]
fn receive_acks_only_complete_authorized_files_and_deduplicates() {
    struct TempInbox(PathBuf);
    impl Drop for TempInbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let inbox = TempInbox(
        env::temp_dir().join(format!("piulink-rust-files-{:016x}", rand::random::<u64>())),
    );
    fs::create_dir(&inbox.0).unwrap();
    let stopped = AtomicBool::new(false);
    let timing = TransferTiming::new(&stopped, HANDSHAKE_TIMEOUT, Some(TRANSFER_LIMIT));

    let file = "../报告.txt";
    let feed = |token: &str, body: &[u8], size| {
        let header = encode_header(DEVICE, token, file, size).unwrap();
        let mut wire = header.to_vec();
        wire.extend_from_slice(body);
        MemoryConnection {
            read: Cursor::new(wire),
            ..Default::default()
        }
    };
    for mut invalid in [
        feed(TOKEN, b"short", 10),
        feed("abcdef0123456789abcdef0123456789", b"payload", 7),
    ] {
        assert!(receive_file(
            &mut invalid,
            &inbox.0,
            DEVICE,
            |wire| require_token(wire, TOKEN),
            &timing,
            |_| panic!("invalid transfer reported as saved")
        )
        .is_err());
        assert_eq!(invalid.written, [0]);
        assert_eq!(fs::read_dir(&inbox.0).unwrap().count(), 0);
    }

    let mut saved = Vec::new();
    for payload in [b"first".as_slice(), b"first", b"second"] {
        let mut connection = feed(TOKEN, payload, payload.len() as u64);
        receive_file(
            &mut connection,
            &inbox.0,
            DEVICE,
            |wire| require_token(wire, TOKEN),
            &timing,
            |path| {
                assert_eq!(fs::read(&path).unwrap(), payload);
                assert_eq!(path.parent(), Some(inbox.0.as_path()));
                saved.push(path);
            },
        )
        .unwrap();
        assert_eq!(connection.written, [1]);
    }
    assert_eq!(saved[0], saved[1]);
    assert_ne!(saved[0], saved[2]);
    assert_eq!(fs::read_dir(&inbox.0).unwrap().count(), 2);
}

#[test]
fn direct_listener_accepts_ipv4_and_ipv6() {
    let listener = listen(Ipv6Addr::UNSPECIFIED.into(), 0).unwrap();
    let port = listener.local_addr().unwrap().port();
    for ip in [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()] {
        let target = SocketAddr::new(ip, port);
        let _connected = TcpStream::connect_timeout(&target, Duration::from_secs(2)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match listener.accept() {
                Ok(_) => break,
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("cannot accept {target}: {error}"),
            }
        }
    }
}

#[test]
fn chunked_body_decoder_and_header_sanitization() {
    use super::session::{copy_chunked_body, percent_decode_header};
    let wire = b"5;ext=1\r\nhello\r\n6\r\n world\r\n0\r\nX-Trailer: ok\r\n\r\n";
    let mut cursor = io::Cursor::new(&wire[..]);
    let dir = Scratch::new();
    fs::create_dir_all(&dir.0).unwrap();
    let out_path = dir.0.join("out.txt");
    let mut out = fs::File::create(&out_path).unwrap();
    let mut received = 0u64;
    let mut calls = Vec::new();
    copy_chunked_body(
        &mut cursor,
        |_| Ok(()),
        &mut out,
        &mut received,
        &mut |done, total| calls.push((done, total)),
    )
    .unwrap();
    drop(out);
    assert_eq!(received, 11);
    assert_eq!(fs::read_to_string(&out_path).unwrap(), "hello world");
    assert_eq!(calls, vec![(5, 0), (11, 0)]);

    // P2-184: %00 and ASCII control chars must be stripped at percent_decode_header exit.
    assert_eq!(percent_decode_header("report%00%0A%1B.txt"), "report.txt");
}
