use std::{io, net::SocketAddr};

use super::Channel;

#[derive(Debug)]
pub(super) struct RtspResponse {
    pub(super) status: u16,
    pub(super) fields: Vec<(String, String)>,
    pub(super) body: Vec<u8>,
}

impl RtspResponse {
    pub(super) fn parse(msg: &[u8], seq: u32) -> io::Result<Self> {
        let (mut r, body) = Self::parse_header(msg, seq)?;
        if let Some(expected) = r.body_length()? {
            if body.len() < expected {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Incomplete RTSP body",
                ));
            }
            r.body.extend_from_slice(&body[..expected]);
        } else {
            r.body.extend_from_slice(body);
        }
        Ok(r)
    }

    pub(super) fn parse_header(msg: &[u8], seq: u32) -> io::Result<(Self, &[u8])> {
        let end = msg
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Incomplete RTSP header"))?;
        let hdr = std::str::from_utf8(&msg[..end])
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid RTSP UTF-8"))?;
        let mut lines = hdr.split("\r\n");
        let mut status_parts = lines.next().unwrap_or_default().split_ascii_whitespace();
        if status_parts.next() != Some("RTSP/1.0") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Unexpected RTSP version",
            ));
        }
        let status: u16 = status_parts
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid RTSP status"))?;
        let mut fields = Vec::new();
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                fields.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
        }
        let r = Self {
            status,
            fields,
            body: Vec::new(),
        };
        if let Some(raw_cseq) = r.get("cseq") {
            if raw_cseq.parse::<u32>().ok() != Some(seq) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "RTSP CSeq mismatch"));
            }
        } else if status == 200 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "RTSP CSeq mismatch"));
        }
        Ok((r, &msg[end + 4..]))
    }

    pub(super) fn get(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub(super) fn body_length(&self) -> io::Result<Option<usize>> {
        self.get("content-length")
            .map(|v| {
                v.parse::<usize>()
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Bad Content-Length"))
            })
            .transpose()
    }
}

pub(super) fn server_address(
    mut peer: SocketAddr,
    resp: &RtspResponse,
    fallback: Option<u16>,
) -> io::Result<SocketAddr> {
    let port = resp
        .get("transport")
        .and_then(|t| {
            t.split(';')
                .find_map(|p| p.trim().strip_prefix("server_port="))
        })
        .and_then(|v| v.split('-').next()?.parse::<u16>().ok())
        .filter(|&p| p != 0)
        .or(fallback)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Missing server_port"))?;
    peer.set_port(port);
    Ok(peer)
}

pub(super) fn media_channel(
    peer: SocketAddr,
    resp: &RtspResponse,
    fallback: Option<u16>,
) -> io::Result<Channel> {
    let ping = resp
        .get("x-ss-ping-payload")
        .and_then(|v| <[u8; 16]>::try_from(v.as_bytes()).ok());
    Ok(Channel {
        peer: server_address(peer, resp, fallback)?,
        ping,
    })
}
