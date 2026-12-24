use crate::{rtsp_record, rtsp_request};
use anyhow::{ensure, Context, Result};
use std::{
    io::{Read, Write},
    net::TcpStream,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub(crate) struct Request<'a> {
    pub(crate) method: &'a str,
    pub(super) target: &'a str,
    pub(super) body: &'a str,
    pub(super) cseq: u32,
    pub(super) host: Option<&'a str>,
    pub(super) keep_alive: bool,
    headers: &'a str,
}

impl<'a> Request<'a> {
    pub(crate) fn header(&self, name: &str) -> Option<&'a str> {
        self.headers
            .split("\r\n")
            .filter_map(|line| line.split_once(':'))
            .find(|(k, _)| k.trim().eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim())
    }

    pub(crate) fn parse_any(msg: &'a str) -> Result<Self> {
        Self::parse_inner(msg, None)
    }

    pub(super) fn parse(msg: &'a str, session_id: &str) -> Result<Self> {
        Self::parse_inner(msg, Some(session_id))
    }

    fn parse_inner(msg: &'a str, expected_session_id: Option<&str>) -> Result<Self> {
        let (head, body) = msg.split_once("\r\n\r\n").context("missing RTSP header")?;
        let (line, headers) = head.split_once("\r\n").context("missing RTSP headers")?;
        let mut request = line.split_whitespace();
        let method = request.next().context("missing RTSP method")?;
        let target = request.next().context("missing RTSP target")?;
        ensure!(request.next() == Some("RTSP/1.0"), "invalid RTSP request");
        let unique_field = |name: &str| -> Result<Option<&'a str>> {
            let mut found: Option<&'a str> = None;
            for (k, v) in headers
                .split("\r\n")
                .filter_map(|line| line.split_once(':'))
            {
                if k.trim().eq_ignore_ascii_case(name) {
                    ensure!(found.is_none(), "duplicate RTSP header: {name}");
                    found = Some(v.trim());
                }
            }
            Ok(found)
        };
        let cseq = unique_field("CSeq")?.context("missing CSeq")?.parse()?;
        let len = unique_field("Content-Length")?
            .unwrap_or("0")
            .parse::<usize>()?;
        ensure!(len == body.len(), "invalid SDP length");
        if let Some(id) = unique_field("Session")? {
            if let Some(expected) = expected_session_id {
                ensure!(id == expected, "unexpected session ID");
            }
        }
        let keep_alive = headers
            .split("\r\n")
            .filter_map(|line| line.split_once(':'))
            .any(|(k, value)| {
                k.trim().eq_ignore_ascii_case("Connection")
                    && value
                        .split(',')
                        .any(|token| token.trim().eq_ignore_ascii_case("keep-alive"))
            });
        Ok(Self {
            method,
            target,
            body,
            cseq,
            host: unique_field("Host")?,
            keep_alive,
            headers,
        })
    }
}

pub(super) fn parse_cseq(msg: &str) -> Option<u32> {
    let head = msg.split_once("\r\n\r\n").map_or(msg, |(head, _)| head);
    head.split("\r\n")
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("CSeq"))
        .and_then(|(_, v)| v.trim().parse().ok())
}

pub(super) fn reject_request(
    socket: &mut TcpStream,
    key: &[u8; 16],
    outgoing: &mut u32,
    cseq: Option<u32>,
    error: anyhow::Error,
) {
    eprintln!("Rejected RTSP record: {error}");
    if let Err(reply_error) = send_bad_request(socket, key, outgoing, cseq) {
        eprintln!("Unable to send encrypted RTSP error: {reply_error}");
    }
}

pub(super) fn send_bad_request(
    socket: &mut TcpStream,
    key: &[u8; 16],
    outgoing: &mut u32,
    cseq: Option<u32>,
) -> Result<()> {
    *outgoing = (*outgoing)
        .checked_add(1)
        .context("RTSP sequence exhausted")?;
    let mut record = vec![0; rtsp_record::HEADER];
    if let Some(cseq) = cseq {
        let body = format!("RTSP/1.0 400 BAD REQUEST\r\nCSeq: {cseq}\r\n\r\n");
        record.extend_from_slice(body.as_bytes());
    } else {
        record.extend_from_slice(b"RTSP/1.0 400 BAD REQUEST\r\n\r\n");
    }
    ensure!(
        rtsp_record::seal(key, true, *outgoing, &mut record),
        "RTSP error reply encryption failed"
    );
    socket.write_all(&record)?;
    Ok(())
}

#[cfg(test)]
pub(super) fn read_request(socket: &mut TcpStream, key: &[u8; 16]) -> Result<(u32, String)> {
    read_request_with_timeout(socket, key, Duration::from_secs(2), &AtomicBool::new(false))
}

pub(super) fn await_first_byte(
    socket: &mut TcpStream,
    timeout: Duration,
    stop: &AtomicBool,
) -> std::io::Result<Option<u8>> {
    use std::io::ErrorKind;
    let deadline = Instant::now() + timeout;
    let mut byte = [0u8; 1];
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(None);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(None);
        }
        socket.set_read_timeout(Some(remaining.min(Duration::from_millis(50))))?;
        match socket.read(&mut byte) {
            Ok(0) => return Ok(None),
            Ok(_) => return Ok(Some(byte[0])),
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock
                ) =>
            {
                continue;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        }
    }
}

pub(super) fn read_request_after_first_byte(
    socket: &mut TcpStream,
    first_byte: u8,
    key: &[u8; 16],
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<(u32, String)> {
    let deadline = Instant::now() + timeout;
    let mut header = [0; rtsp_record::HEADER];
    header[0] = first_byte;
    read_exact_before(socket, &mut header[1..], deadline, stop)?;
    finish_request_record(socket, header, key, deadline, stop)
}

#[cfg(test)]
pub(super) fn read_request_with_timeout(
    socket: &mut TcpStream,
    key: &[u8; 16],
    timeout: Duration,
    stop: &AtomicBool,
) -> Result<(u32, String)> {
    let deadline = Instant::now() + timeout;
    let mut header = [0; rtsp_record::HEADER];
    read_exact_before(socket, &mut header, deadline, stop)?;
    finish_request_record(socket, header, key, deadline, stop)
}

fn finish_request_record(
    socket: &mut TcpStream,
    header: [u8; rtsp_record::HEADER],
    key: &[u8; 16],
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<(u32, String)> {
    rtsp_request::decode(header, key, |body| {
        read_exact_before(socket, body, deadline, stop)?;
        Ok(())
    })
}

fn read_exact_before(
    socket: &mut TcpStream,
    buffer: &mut [u8],
    deadline: Instant,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    use std::io::ErrorKind;

    let mut received = 0;
    while received < buffer.len() {
        if stop.load(Ordering::Acquire) {
            return Err(ErrorKind::Interrupted.into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "RTSP record read deadline expired",
            ));
        }
        // Allow shutdown to interrupt an incomplete record while preserving
        // the same overall deadline across the header and payload.
        socket.set_read_timeout(Some(remaining.min(Duration::from_millis(50))))?;
        match socket.read(&mut buffer[received..]) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(size) => received += size,
            Err(error) if matches!(
                error.kind(),
                ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock
            ) => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Request;

    #[test]
    fn rejects_duplicate_critical_rtsp_headers() {
        let valid = "OPTIONS rtsp://127.0.0.1/ RTSP/1.0\r\nCSeq: 1\r\n\r\n";
        assert!(Request::parse(valid, "sess1").is_ok());

        let dup_len =
            "ANNOUNCE rtsp://127.0.0.1/ RTSP/1.0\r\nCSeq: 2\r\nContent-Length: 0\r\ncontent-length: 0\r\n\r\n";
        assert!(Request::parse(dup_len, "sess1").is_err());

        let dup_sess =
            "PLAY rtsp://127.0.0.1/ RTSP/1.0\r\nCSeq: 3\r\nSession: sess1\r\nSession: sess1\r\n\r\n";
        assert!(Request::parse(dup_sess, "sess1").is_err());

        let dup_cseq = "OPTIONS rtsp://127.0.0.1/ RTSP/1.0\r\nCSeq: 1\r\nCSeq: 2\r\n\r\n";
        assert!(Request::parse(dup_cseq, "sess1").is_err());
    }
}
