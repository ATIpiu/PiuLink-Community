use std::{
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, TcpStream},
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};

use piulink_wire::rtsp_record;

use super::{
    enet::is_transient_udp_error,
    route::is_private_ip,
    transport::{
        cleartext_rtsp_message_len, tcp_connect_attempt_timeout, write_all_before, RtspClient,
    },
    POLL,
};

struct FlakyWriter {
    remaining_would_block: usize,
    written: Vec<u8>,
}

impl Write for FlakyWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.remaining_would_block > 0 {
            self.remaining_would_block -= 1;
            return Err(io::Error::from(io::ErrorKind::WouldBlock));
        }
        let n = buf.len().min(3);
        self.written.extend_from_slice(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn cgnat_100_64_addresses_are_not_treated_as_local_lan() {
    assert!(!is_private_ip(IpAddr::V4(Ipv4Addr::new(100, 69, 75, 127))));
    assert!(!is_private_ip(IpAddr::V4(Ipv4Addr::new(100, 127, 255, 254))));
    assert!(is_private_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10))));
    assert!(is_private_ip(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))));
}

#[test]
fn write_all_before_retries_transient_timeouts() {
    let mut writer = FlakyWriter {
        remaining_would_block: 3,
        written: Vec::new(),
    };
    let deadline = Instant::now() + Duration::from_secs(2);
    write_all_before(&mut writer, b"OPTIONS / RTSP/1.0", deadline, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(writer.written, b"OPTIONS / RTSP/1.0");
}

#[test]
fn connect_attempt_timeout_allows_high_rtt_without_exceeding_3s() {
    let now = Instant::now();
    assert_eq!(
        tcp_connect_attempt_timeout(now + Duration::from_secs(10), now),
        Duration::from_secs(3)
    );
    assert_eq!(
        tcp_connect_attempt_timeout(now + Duration::from_millis(800), now),
        Duration::from_millis(800)
    );
    assert_eq!(
        tcp_connect_attempt_timeout(now + Duration::from_millis(50), now),
        POLL
    );
}

fn read_encrypted_request(stream: &mut TcpStream, key: &[u8; 16]) -> io::Result<(u32, String)> {
    let mut header = [0u8; rtsp_record::HEADER];
    stream.read_exact(&mut header)?;
    let size = rtsp_record::encrypted_payload_length(header[..4].try_into().unwrap())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad record"))?
        as usize;
    let mut record = vec![0u8; rtsp_record::HEADER + size];
    record[..rtsp_record::HEADER].copy_from_slice(&header);
    stream.read_exact(&mut record[rtsp_record::HEADER..])?;
    if !rtsp_record::open(key, false, &mut record) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "auth failed"));
    }
    let seq = u32::from_be_bytes(record[4..8].try_into().unwrap());
    let text = String::from_utf8(record[rtsp_record::HEADER..].to_vec())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok((seq, text))
}

fn send_encrypted_reply(
    stream: &mut TcpStream,
    key: &[u8; 16],
    outgoing: u32,
    cseq: u32,
    keep_alive: bool,
) -> io::Result<()> {
    let ka = if keep_alive { "Connection: keep-alive\r\n" } else { "" };
    let body = format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\n{ka}Content-Length: 0\r\n\r\n");
    let mut record = vec![0u8; rtsp_record::HEADER];
    record.extend_from_slice(body.as_bytes());
    assert!(rtsp_record::seal(key, true, outgoing, &mut record));
    stream.write_all(&record)?;
    stream.flush()
}

#[test]
fn encrypted_rtsp_client_reuses_single_tcp_connection_with_keep_alive_host() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering as AtomicOrdering},
        Arc,
    };

    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let key = [0x44; 16];
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_srv = Arc::clone(&accepts);
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        accepts_srv.fetch_add(1, AtomicOrdering::SeqCst);
        for outgoing in 1u32..=3 {
            let (_seq, msg) = read_encrypted_request(&mut stream, &key).unwrap();
            assert!(msg.contains("Connection: keep-alive\r\n") || msg.starts_with("PLAY "));
            let cseq: u32 = msg
                .lines()
                .find_map(|l| l.strip_prefix("CSeq: "))
                .unwrap()
                .parse()
                .unwrap();
            let keep_alive = !msg.starts_with("PLAY ");
            send_encrypted_reply(&mut stream, &key, outgoing, cseq, keep_alive).unwrap();
        }
    });

    let authority = addr.to_string();
    let stopped = AtomicBool::new(false);
    let mut client = RtspClient {
        peer: addr,
        authority: &authority,
        enet: None,
        tcp_stream: None,
        key: Some(&key),
        client_version: 14,
        major: 7,
        network_handle: 0,
        stopped: &stopped,
        request_seq: 0,
        server_seq: 0,
    };
    let target = format!("rtspenc://{authority}");
    client.exchange("OPTIONS", &target, &[], &[]).unwrap();
    assert!(client.tcp_stream.is_some());
    client.exchange("DESCRIBE", &target, &[], &[]).unwrap();
    assert!(client.tcp_stream.is_some());
    client.exchange("PLAY", "/", &[], &[]).unwrap();
    assert!(client.tcp_stream.is_none());
    server.join().unwrap();
    assert_eq!(accepts.load(AtomicOrdering::SeqCst), 1);
}

#[test]
fn encrypted_rtsp_client_falls_back_when_host_omits_keep_alive() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering as AtomicOrdering},
        Arc,
    };

    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let key = [0x45; 16];
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_srv = Arc::clone(&accepts);
    let server = thread::spawn(move || {
        for outgoing in 1u32..=3 {
            let (mut stream, _) = listener.accept().unwrap();
            accepts_srv.fetch_add(1, AtomicOrdering::SeqCst);
            let (_seq, msg) = read_encrypted_request(&mut stream, &key).unwrap();
            let cseq: u32 = msg
                .lines()
                .find_map(|l| l.strip_prefix("CSeq: "))
                .unwrap()
                .parse()
                .unwrap();
            send_encrypted_reply(&mut stream, &key, outgoing, cseq, false).unwrap();
        }
    });

    let authority = addr.to_string();
    let stopped = AtomicBool::new(false);
    let mut client = RtspClient {
        peer: addr,
        authority: &authority,
        enet: None,
        tcp_stream: None,
        key: Some(&key),
        client_version: 14,
        major: 7,
        network_handle: 0,
        stopped: &stopped,
        request_seq: 0,
        server_seq: 0,
    };
    let target = format!("rtspenc://{authority}");
    client.exchange("OPTIONS", &target, &[], &[]).unwrap();
    assert!(client.tcp_stream.is_none());
    client.exchange("DESCRIBE", &target, &[], &[]).unwrap();
    assert!(client.tcp_stream.is_none());
    client.exchange("PLAY", "/", &[], &[]).unwrap();
    server.join().unwrap();
    assert_eq!(accepts.load(AtomicOrdering::SeqCst), 3);
}

#[test]
fn cleartext_rtsp_message_len_handles_content_length_describe_eof_and_bodyless_replies() {
    // 1. Explicit Content-Length waits for full body and returns exact total length.
    let partial = b"RTSP/1.0 200 OK\r\nCSeq: 1\r\nContent-Length: 5\r\n\r\nabc";
    assert_eq!(cleartext_rtsp_message_len(partial, true).unwrap(), None);
    let full = b"RTSP/1.0 200 OK\r\nCSeq: 1\r\nContent-Length: 5\r\n\r\nabcdeEXTRA";
    assert_eq!(
        cleartext_rtsp_message_len(full, true).unwrap(),
        Some(full.len() - 5)
    );

    // 2. Missing Content-Length on DESCRIBE, Content-Type, or already-received body bytes returns None (read to EOF).
    let describe_no_cl = b"RTSP/1.0 200 OK\r\nCSeq: 2\r\n\r\n";
    assert_eq!(
        cleartext_rtsp_message_len(describe_no_cl, true).unwrap(),
        None
    );
    let with_ct = b"RTSP/1.0 200 OK\r\nCSeq: 2\r\nContent-Type: application/sdp\r\n\r\n";
    assert_eq!(cleartext_rtsp_message_len(with_ct, false).unwrap(), None);
    let with_trailing_body = b"RTSP/1.0 200 OK\r\nCSeq: 2\r\n\r\nv=0\r\n";
    assert_eq!(
        cleartext_rtsp_message_len(with_trailing_body, false).unwrap(),
        None
    );

    // 3. Bodyless non-DESCRIBE reply without Content-Length or Content-Type completes at header_end.
    let bodyless = b"RTSP/1.0 200 OK\r\nCSeq: 3\r\nSession: 123\r\n\r\n";
    assert_eq!(
        cleartext_rtsp_message_len(bodyless, false).unwrap(),
        Some(bodyless.len())
    );
}

#[test]
fn legacy_enet_rtsp_treats_wsa_connreset_and_connrefused_as_transient() {
    assert!(is_transient_udp_error(&io::Error::from_raw_os_error(10054)));
    assert!(is_transient_udp_error(&io::Error::from_raw_os_error(10061)));
    assert!(is_transient_udp_error(&io::Error::new(
        io::ErrorKind::ConnectionReset,
        "reset"
    )));
    assert!(is_transient_udp_error(&io::Error::new(
        io::ErrorKind::WouldBlock,
        "would block"
    )));
    assert!(!is_transient_udp_error(&io::Error::new(
        io::ErrorKind::PermissionDenied,
        "denied"
    )));
}
