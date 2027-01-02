use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

use piulink_wire::rtsp_record;
use socket2::{Domain, Protocol, Socket, Type};

use super::{
    enet::LegacyEnet,
    response::RtspResponse,
    DATE, EXCHANGE_TIMEOUT, MAX_MESSAGE, POLL,
};

fn read_array_4(bytes: &[u8], start: usize) -> io::Result<[u8; 4]> {
    bytes
        .get(start..start + 4)
        .and_then(|slice| slice.try_into().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Truncated RTSP header bytes"))
}

pub(super) fn cleartext_rtsp_message_len(reply: &[u8], expect_body: bool) -> io::Result<Option<usize>> {
    let Some(pos) = reply.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Ok(None);
    };
    let header_end = pos + 4;
    let headers = std::str::from_utf8(&reply[..pos])
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid RTSP header"))?;
    let mut content_length: Option<usize> = None;
    let mut has_content_type = false;
    for line in headers.split("\r\n").skip(1) {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim();
            if name.eq_ignore_ascii_case("Content-Length") {
                content_length = Some(value.trim().parse::<usize>().map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidData, "Invalid RTSP Content-Length")
                })?);
            } else if name.eq_ignore_ascii_case("Content-Type") {
                has_content_type = true;
            }
        }
    }
    if let Some(length) = content_length {
        let total = header_end
            .checked_add(length)
            .filter(|&len| len <= MAX_MESSAGE)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "RTSP reply too large"))?;
        Ok((reply.len() >= total).then_some(total))
    } else if expect_body || has_content_type || reply.len() > header_end {
        Ok(None)
    } else {
        Ok(Some(header_end))
    }
}

pub(super) struct RtspClient<'a> {
    pub(super) peer: SocketAddr,
    pub(super) authority: &'a str,
    pub(super) enet: Option<LegacyEnet>,
    pub(super) tcp_stream: Option<TcpStream>,
    pub(super) key: Option<&'a [u8; 16]>,
    pub(super) client_version: i32,
    pub(super) major: i32,
    pub(super) network_handle: u64,
    pub(super) stopped: &'a AtomicBool,
    pub(super) request_seq: u32,
    pub(super) server_seq: u32,
}

impl RtspClient<'_> {
    pub(super) fn setup(&mut self, target: &str, session: Option<&str>) -> io::Result<RtspResponse> {
        let transport = if self.enet.is_some() && self.major < 6 {
            " "
        } else {
            "unicast;X-GS-ClientPort=50000-50001"
        };
        let mut headers = vec![("Transport", transport), DATE];
        if let Some(s) = session {
            headers.push(("Session", s));
        }
        self.exchange("SETUP", target, &headers, &[])
    }

    pub(super) fn exchange(
        &mut self,
        method: &str,
        target: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> io::Result<RtspResponse> {
        self.request_seq = self.request_seq.saturating_add(1);
        let mut message = vec![
            0;
            if self.key.is_some() {
                rtsp_record::HEADER
            } else {
                0
            }
        ];
        write!(
            message,
            "{method} {target} RTSP/1.0\r\nCSeq: {}\r\nX-GS-ClientVersion: {}\r\n",
            self.request_seq, self.client_version
        )?;
        if self.enet.is_none() {
            write!(message, "Host: {}\r\n", self.authority)?;
            if self.key.is_some() && method != "PLAY" {
                write!(message, "Connection: keep-alive\r\n")?;
            }
        }
        for (k, v) in headers {
            write!(message, "{k}: {v}\r\n")?;
        }
        if self.enet.is_none() || !body.is_empty() {
            write!(message, "Content-Length: {}\r\n", body.len())?;
        }
        message.extend_from_slice(b"\r\n");

        let resp = if let Some(ref mut enet) = self.enet {
            enet.exchange(
                self.stopped,
                self.request_seq,
                message,
                body,
                method == "DESCRIBE",
            )?
        } else {
            self.exchange_tcp(message, body, method == "DESCRIBE")?
        };
        if resp.status != 200 {
            return Err(io::Error::other(format!(
                "RTSP {method} failed with status {}",
                resp.status
            )));
        }
        Ok(resp)
    }

    fn exchange_tcp(
        &mut self,
        mut message: Vec<u8>,
        body: &[u8],
        expect_body: bool,
    ) -> io::Result<RtspResponse> {
        let deadline = Instant::now() + EXCHANGE_TIMEOUT;
        message.extend_from_slice(body);
        if let Some(key) = self.key {
            if !rtsp_record::seal(key, false, self.request_seq, &mut message) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "RTSP seal failed"));
            }
        }
        let mut retried = false;
        let stream = loop {
            let reused = self.tcp_stream.is_some();
            let mut stream = match self.tcp_stream.take() {
                Some(s) => s,
                None => self.connect_tcp(deadline)?,
            };
            stream.set_nodelay(true)?;
            stream.set_read_timeout(Some(POLL))?;
            stream.set_write_timeout(Some(POLL))?;
            let mut stale = false;
            for chunk in message.chunks(536) {
                match write_all_before(&mut stream, chunk, deadline, self.stopped) {
                    Ok(()) => {}
                    Err(e)
                        if reused
                            && !retried
                            && matches!(
                                e.kind(),
                                io::ErrorKind::BrokenPipe
                                    | io::ErrorKind::ConnectionReset
                                    | io::ErrorKind::ConnectionAborted
                                    | io::ErrorKind::UnexpectedEof
                                    | io::ErrorKind::WriteZero
                            ) =>
                    {
                        stale = true;
                        break;
                    }
                    Err(e) => return Err(e),
                }
            }
            if stale {
                retried = true;
                check_deadline(self.stopped, deadline)?;
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            let mut reply = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                check_deadline(self.stopped, deadline)?;
                match stream.read(&mut buf) {
                    Ok(0) => {
                        if reply.is_empty() {
                            if !reused || retried {
                                return Err(io::Error::new(
                                    io::ErrorKind::UnexpectedEof,
                                    "Empty RTSP reply",
                                ));
                            }
                            stale = true;
                            break;
                        }
                        if self.key.is_some() {
                            return Err(io::Error::new(
                                io::ErrorKind::UnexpectedEof,
                                "Truncated encrypted RTSP reply",
                            ));
                        }
                        break;
                    }
                    Ok(n) if n <= MAX_MESSAGE - reply.len() => reply.extend_from_slice(&buf[..n]),
                    Ok(_) => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "RTSP reply too large",
                        ))
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::Interrupted
                                | io::ErrorKind::TimedOut
                                | io::ErrorKind::WouldBlock
                        ) =>
                    {
                        continue
                    }
                    Err(e)
                        if reused
                            && !retried
                            && reply.is_empty()
                            && matches!(
                                e.kind(),
                                io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                            ) =>
                    {
                        stale = true;
                        break;
                    }
                    Err(e) => return Err(e),
                }
                if self.key.is_some() && reply.len() >= 4 {
                    let header_len = read_array_4(&reply, 0)?;
                    let size = rtsp_record::encrypted_payload_length(header_len)
                        .ok_or_else(|| {
                            io::Error::new(io::ErrorKind::InvalidData, "Cleartext RTSP reply")
                        })? as usize;
                    if size > MAX_MESSAGE - rtsp_record::HEADER {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "Oversized RTSP record",
                        ));
                    }
                    if reply.len() >= size + rtsp_record::HEADER {
                        reply.truncate(size + rtsp_record::HEADER);
                        break;
                    }
                } else if self.key.is_none() {
                    if let Some(total) = cleartext_rtsp_message_len(&reply, expect_body)? {
                        reply.truncate(total);
                        break;
                    }
                }
            }
            if stale {
                retried = true;
                check_deadline(self.stopped, deadline)?;
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            break (stream, reply);
        };
        let (stream, mut reply) = stream;
        let clear = if let Some(key) = self.key {
            if !rtsp_record::open(key, true, &mut reply) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "RTSP auth failed",
                ));
            }
            let seq = u32::from_be_bytes(read_array_4(&reply, 4)?);
            if seq <= self.server_seq {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "RTSP replay"));
            }
            self.server_seq = seq;
            &reply[rtsp_record::HEADER..]
        } else {
            reply.as_slice()
        };
        let resp = RtspResponse::parse(clear, self.request_seq)?;
        let keep_alive = self.key.is_some()
            && resp.get("connection").is_some_and(|v| {
                v.split(',')
                    .any(|token| token.trim().eq_ignore_ascii_case("keep-alive"))
            });
        if keep_alive {
            self.tcp_stream = Some(stream);
        }
        Ok(resp)
    }

    fn connect_tcp(&self, deadline: Instant) -> io::Result<TcpStream> {
        let domain = if self.peer.is_ipv4() {
            Domain::IPV4
        } else {
            Domain::IPV6
        };
        // Allow a short listener-startup race, but fail over promptly on explicit refusals.
        let refusal_deadline = Instant::now() + Duration::from_millis(750);
        loop {
            check_deadline(self.stopped, deadline)?;
            let attempt_timeout = tcp_connect_attempt_timeout(deadline, Instant::now());
            let sock = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
            if let Err(err) = crate::bind_socket_to_network(&sock, self.network_handle) {
                eprintln!("RTSP socket bind_socket_to_network failed: {err}");
            }
            let connect_res = if attempt_timeout <= Duration::from_millis(50) {
                sock.connect_timeout(&self.peer.into(), attempt_timeout)
                    .map(|()| sock)
            } else {
                let peer_addr = self.peer;
                let (tx, rx) = std::sync::mpsc::channel::<io::Result<Socket>>();
                match thread::Builder::new()
                    .name("pl-rtsp-tcp".into())
                    .spawn(move || {
                        let res = sock
                            .connect_timeout(&peer_addr.into(), attempt_timeout)
                            .map(|()| sock);
                        let _ = tx.send(res);
                    }) {
                    Ok(_) => loop {
                        check_deadline(self.stopped, deadline)?;
                        match rx.recv_timeout(POLL) {
                            Ok(res) => break res,
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                                break Err(io::Error::other("RTSP connect worker disconnected"));
                            }
                        }
                    },
                    Err(e) => Err(e),
                }
            };
            match connect_res {
                Err(e) if e.kind() == io::ErrorKind::ConnectionRefused
                    && Instant::now() >= refusal_deadline => return Err(e),
                Ok(connected_sock) => {
                    let stream: TcpStream = connected_sock.into();
                    let _ = stream.set_nodelay(true);
                    return Ok(stream);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                            | io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    check_deadline(self.stopped, deadline)?;
                    thread::sleep(Duration::from_millis(25));
                }
                Err(e) => return Err(e),
            }
        }
    }
}

pub(super) fn check_deadline(stopped: &AtomicBool, deadline: Instant) -> io::Result<()> {
    if stopped.load(Ordering::Acquire) {
        Err(io::Error::new(io::ErrorKind::Interrupted, "RTSP interrupted"))
    } else if Instant::now() >= deadline {
        Err(io::Error::new(io::ErrorKind::TimedOut, "RTSP timed out"))
    } else {
        Ok(())
    }
}

pub(super) fn tcp_connect_attempt_timeout(deadline: Instant, now: Instant) -> Duration {
    deadline
        .saturating_duration_since(now)
        .min(Duration::from_secs(3))
        .max(POLL)
}

pub(super) fn write_all_before<W: Write>(
    writer: &mut W,
    mut data: &[u8],
    deadline: Instant,
    stopped: &AtomicBool,
) -> io::Result<()> {
    while !data.is_empty() {
        check_deadline(stopped, deadline)?;
        match writer.write(data) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "RTSP socket closed during write",
                ))
            }
            Ok(n) => data = &data[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                ) =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::{
        atomic::{AtomicUsize, Ordering as AtomicOrdering},
        Arc,
    };

    fn read_encrypted(stream: &mut TcpStream, key: &[u8; 16]) -> io::Result<(u32, String)> {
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

    fn write_encrypted_ok(
        stream: &mut TcpStream,
        key: &[u8; 16],
        outgoing: u32,
        cseq: u32,
        keep_alive: bool,
    ) -> io::Result<()> {
        let ka = if keep_alive {
            "Connection: keep-alive\r\n"
        } else {
            ""
        };
        let body = format!("RTSP/1.0 200 OK\r\nCSeq: {cseq}\r\n{ka}Content-Length: 0\r\n\r\n");
        let mut record = vec![0u8; rtsp_record::HEADER];
        record.extend_from_slice(body.as_bytes());
        assert!(rtsp_record::seal(key, true, outgoing, &mut record));
        stream.write_all(&record)?;
        stream.flush()
    }

    #[test]
    fn explicit_refusal_returns_before_exchange_deadline() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let key = [0x51; 16];
        let authority = addr.to_string();
        let stopped = AtomicBool::new(false);
        let client = RtspClient {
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
        let now = Instant::now();
        let e = client.connect_tcp(now + Duration::from_secs(10)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::ConnectionRefused);
        assert!(now.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn stale_keep_alive_recovers_on_single_retry() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let key = [0x51; 16];
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = Arc::clone(&accepts);
        let server = thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            accepts_srv.fetch_add(1, AtomicOrdering::SeqCst);
            let (_seq, msg) = read_encrypted(&mut s1, &key).unwrap();
            let cseq: u32 = msg
                .lines()
                .find_map(|l| l.strip_prefix("CSeq: "))
                .unwrap()
                .parse()
                .unwrap();
            write_encrypted_ok(&mut s1, &key, 1, cseq, true).unwrap();
            // Simulate server closing idle keep-alive socket before reading next request.
            drop(s1);

            let (mut s2, _) = listener.accept().unwrap();
            accepts_srv.fetch_add(1, AtomicOrdering::SeqCst);
            let (_seq, msg) = read_encrypted(&mut s2, &key).unwrap();
            let cseq: u32 = msg
                .lines()
                .find_map(|l| l.strip_prefix("CSeq: "))
                .unwrap()
                .parse()
                .unwrap();
            write_encrypted_ok(&mut s2, &key, 2, cseq, false).unwrap();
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
        server.join().unwrap();
        assert_eq!(accepts.load(AtomicOrdering::SeqCst), 2);
    }

    #[test]
    fn lost_reply_on_keep_alive_fails_fast_instead_of_spinning() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let key = [0x52; 16];
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = Arc::clone(&accepts);
        let server = thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            accepts_srv.fetch_add(1, AtomicOrdering::SeqCst);
            let (_seq1, msg1) = read_encrypted(&mut s1, &key).unwrap();
            let cseq1: u32 = msg1
                .lines()
                .find_map(|l| l.strip_prefix("CSeq: "))
                .unwrap()
                .parse()
                .unwrap();
            write_encrypted_ok(&mut s1, &key, 1, cseq1, true).unwrap();
            // Server receives seq=2, advances incoming=2, then drops connection without reply.
            let (seq2, _msg2) = read_encrypted(&mut s1, &key).unwrap();
            drop(s1);

            // On client's single retry, server sees replayed seq2 <= incoming and closes.
            let (mut s2, _) = listener.accept().unwrap();
            accepts_srv.fetch_add(1, AtomicOrdering::SeqCst);
            let (retry_seq, _) = read_encrypted(&mut s2, &key).unwrap();
            assert_eq!(retry_seq, seq2);
            drop(s2);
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
        let start = Instant::now();
        let err = client.exchange("DESCRIBE", &target, &[], &[]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
        assert!(start.elapsed() < Duration::from_secs(2));
        server.join().unwrap();
        assert_eq!(accepts.load(AtomicOrdering::SeqCst), 2);
    }
}
