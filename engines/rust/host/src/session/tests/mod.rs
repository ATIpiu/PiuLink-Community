mod lifecycle;
mod rtsp;

use super::{
    rtsp::{read_request_with_timeout, send_bad_request},
    transport::Transport,
    Active, Registry, Sessions,
};
use crate::{
    diagnostics::Diagnostics,
    display_modes::DisplayModes,
    encoder_policy::Selection,
    listener::HostAddress,
    media, rtsp_record,
    teardown_watchdog::SessionStop,
};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    sync::{
        atomic::AtomicBool,
        Arc, Mutex, Weak,
    },
    thread,
    time::Duration,
};

pub(super) fn active_session(owner: Vec<u8>, done: Arc<AtomicBool>) -> Active {
    let (live, _changes) = media::LiveCapture::channel();
    Active {
        session_id: uuid::Uuid::new_v4().to_string(),
        is_primary: true,
        lease: None,
        output: None,
        encoder: Selection {
            backend: crate::encoder_policy::Backend::Nvenc,
            support: crate::codec_support::CodecSupport::AVC_ONLY,
        },
        live,
        app_id: 1,
        playing: Arc::new(AtomicBool::new(false)),
        owner,
        stop: Arc::new(SessionStop::default()),
        done,
        desktop: None,
    }
}

pub(super) fn test_sessions(active: Active) -> Sessions {
    Sessions {
        registry: Arc::new(Mutex::new(Registry {
            active: vec![active],
            rtsp: Some(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap()),
            ..Registry::default()
        })),
        diagnostics: Arc::new(Diagnostics::default()),
        media_udp: crate::media_udp::MediaUdp::default(),
        control_host: crate::control_transport::ControlHost::default(),
        base: 0,
        audio_sinks: None,
        audio_route: Arc::default(),
        display_modes: DisplayModes::default(),
        fec_percentage: crate::stream_budget::DEFAULT_FEC_PERCENT,
        ping_timeout: Duration::from_secs(1),
        input: crate::input::Settings::read(""),
        windows: Arc::default(),
        teardown_watchdog: None,
    }
}


pub(super) fn loopback() -> HostAddress {
    "127.0.0.1".parse().unwrap()
}

pub(super) fn test_transport(address: HostAddress, encoder: Selection) -> Transport {
    Transport::new(
        &crate::media_udp::MediaUdp::default(),
        &crate::control_transport::ControlHost::default(),
        address, address, None, encoder, Weak::new(),
    )
        .unwrap()
}

pub(super) fn exchange(port: u16, key: &[u8; 16], seq: u32, method: &str) -> Option<String> {
    exchange_to(loopback(), port, key, seq, method)
}

pub(super) fn exchange_to(
    address: HostAddress,
    port: u16,
    key: &[u8; 16],
    seq: u32,
    method: &str,
) -> Option<String> {
    exchange_request(address, port, key, seq, method, "/", "")
}

pub(super) fn exchange_request(
    address: HostAddress,
    port: u16,
    key: &[u8; 16],
    seq: u32,
    method: &str,
    target: &str,
    body: &str,
) -> Option<String> {
    let mut record = exchange_raw(address, port, key, seq, method, target, body);
    if record.is_empty() {
        return None;
    }
    assert!(rtsp_record::open(key, true, &mut record));
    String::from_utf8(record.split_off(24)).ok()
}

pub(super) fn exchange_raw(
    address: HostAddress,
    port: u16,
    key: &[u8; 16],
    seq: u32,
    method: &str,
    target: &str,
    body: &str,
) -> Vec<u8> {
    let mut socket = TcpStream::connect(address.with_port(port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut request = vec![0; 24];
    write!(
        request,
        "{method} {target} RTSP/1.0\r\nCSeq: {seq}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    assert!(rtsp_record::seal(key, false, seq, &mut request));
    socket.write_all(&request).unwrap();
    let mut record = vec![];
    socket.read_to_end(&mut record).unwrap();
    record
}

pub(super) fn rejected_record(input: &[u8], timeout: Duration, close_write: bool) -> (u32, String) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let key = [0x61; 16];
    let server_key = key;
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(timeout)).unwrap();
        socket.set_write_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut outgoing = 0;
        assert!(read_request_with_timeout(
            &mut socket, &server_key, timeout, &AtomicBool::new(false)
        ).is_err());
        send_bad_request(&mut socket, &server_key, &mut outgoing, None).unwrap();
        outgoing
    });
    let mut client = TcpStream::connect(address).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    client.set_write_timeout(Some(Duration::from_secs(1))).unwrap();
    client.write_all(input).unwrap();
    if close_write {
        client.shutdown(Shutdown::Write).unwrap();
    }
    let mut response = Vec::new();
    client.read_to_end(&mut response).unwrap();
    let outgoing = server.join().unwrap();
    assert!(rtsp_record::open(&key, true, &mut response));
    assert_eq!(u32::from_be_bytes(response[4..8].try_into().unwrap()), outgoing);
    let text = String::from_utf8(response.split_off(24)).unwrap();
    assert_eq!(
        text,
        "RTSP/1.0 400 BAD REQUEST\r\n\r\n"
    );
    (outgoing, text)
}
