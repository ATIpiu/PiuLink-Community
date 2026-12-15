use crate::{rtsp_record, rtsp_request};
use anyhow::{bail, ensure, Context, Result};
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub(super) struct Request<'a> {
    pub(super) method: &'a str,
    pub(super) target: &'a str,
    pub(super) body: &'a str,
    pub(super) cseq: u32,
}

impl<'a> Request<'a> {
    pub(super) fn parse(message: &'a str, session: &str) -> Result<Self> {
        let (header, body) = message
            .split_once("\r\n\r\n")
            .context("missing RTSP header")?;
        let (line, fields) = header.split_once("\r\n").context("missing RTSP fields")?;
        let mut request = line.split_ascii_whitespace();
        let method = request.next().context("missing RTSP method")?;
        let target = request.next().context("missing RTSP target")?;
        ensure!(
            request.next() == Some("RTSP/1.0") && request.next().is_none(),
            "invalid RTSP version"
        );
        let field = |name: &str| {
            fields
                .split("\r\n")
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.trim())
        };
        ensure!(
            field("Content-Length").unwrap_or("0").parse::<usize>()? == body.len(),
            "invalid SDP length"
        );
        if let Some(id) = field("Session") {
            let id = id.split(';').next().unwrap_or(id).trim();
            ensure!(id == session, "wrong RTSP session");
        }
        Ok(Self {
            method,
            target,
            body,
            cseq: field("CSeq").context("missing CSeq")?.parse()?,
        })
    }
}

pub(super) fn read_request(
    socket: &mut TcpStream,
    key: &[u8; 16],
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<(u32, String)> {
    let mut header = [0; rtsp_record::HEADER];
    read_before(socket, &mut header, deadline, stop)?;
    rtsp_request::decode(header, key, |body| {
        read_before(socket, body, deadline, stop)
    })
}

fn read_before(
    socket: &mut TcpStream,
    mut target: &mut [u8],
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<()> {
    while !target.is_empty() {
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(50));
        ensure!(
            !timeout.is_zero() && !stop.load(Ordering::Acquire),
            "RTSP read interrupted"
        );
        socket.set_read_timeout(Some(timeout))?;
        match socket.read(target) {
            Ok(0) => bail!("RTSP peer closed"),
            Ok(size) => target = &mut target[size..],
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                ()
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

pub(super) fn send_record(
    socket: &mut TcpStream,
    key: &[u8; 16],
    seq: &mut u32,
    response: &str,
) -> Result<()> {
    *seq = seq.checked_add(1).context("RTSP sequence exhausted")?;
    let mut record = vec![0; rtsp_record::HEADER];
    record.extend_from_slice(response.as_bytes());
    ensure!(
        rtsp_record::seal(key, true, *seq, &mut record),
        "cannot seal RTSP reply"
    );
    socket.write_all(&record)?;
    Ok(())
}
