//! Outer-TCP anti-QoS transport path (`TcpRelayConn`).
//!
//! Wraps a public TCP relay stream (e.g., port 443 / 7443) with 2-byte big-endian
//! length-prefixed datagram framing and implements `webrtc_util::Conn`, allowing the
//! existing QUIC + encrypted media forwarder stack to run cleanly over pure TCP when
//! cross-ISP UDP QoS throttles or drops large video packets.

use crate::Role;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::{
    any::Any,
    io,
    net::SocketAddr,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{
        tcp::{OwnedReadHalf, OwnedWriteHalf},
        TcpStream,
    },
    sync::Mutex,
};
use webrtc_util::Conn;

const MAX_FRAME_BYTES: usize = 65_535;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RelayHello<'a> {
    v: u8,
    lease_id: &'a str,
    ticket: &'a str,
    role: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    fingerprint: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelayAck {
    ok: bool,
    #[serde(default)]
    peer_fingerprint: String,
    #[serde(default)]
    error: String,
}

/// Framed outer-TCP connection implementing `webrtc_util::Conn`.
pub struct TcpRelayConn {
    reader: Mutex<BufReader<OwnedReadHalf>>,
    writer: Mutex<OwnedWriteHalf>,
    local_addr: SocketAddr,
    remote_addr: SocketAddr,
}

impl TcpRelayConn {
    fn from_split(
        reader: BufReader<OwnedReadHalf>,
        writer: OwnedWriteHalf,
        local_addr: SocketAddr,
        remote_addr: SocketAddr,
    ) -> Self {
        Self {
            reader: Mutex::new(reader),
            writer: Mutex::new(writer),
            local_addr,
            remote_addr,
        }
    }
}

#[async_trait]
impl Conn for TcpRelayConn {
    async fn connect(&self, _addr: SocketAddr) -> webrtc_util::Result<()> {
        Ok(())
    }

    async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
        let mut r = self.reader.lock().await;
        let mut hdr = [0u8; 2];
        r.read_exact(&mut hdr).await.map_err(webrtc_util::Error::from)?;
        let len = u16::from_be_bytes(hdr) as usize;
        if len == 0 {
            return Ok(0);
        }
        if len > buf.len() {
            // Drain oversized frame to keep stream framing aligned, then report short buffer.
            let mut discard = vec![0u8; len];
            r.read_exact(&mut discard)
                .await
                .map_err(webrtc_util::Error::from)?;
            return Err(webrtc_util::Error::from(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("tcp relay frame {len} exceeds recv buffer {}", buf.len()),
            )));
        }
        r.read_exact(&mut buf[..len])
            .await
            .map_err(webrtc_util::Error::from)?;
        Ok(len)
    }

    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        let n = self.recv(buf).await?;
        Ok((n, self.remote_addr))
    }

    async fn send(&self, buf: &[u8]) -> webrtc_util::Result<usize> {
        if buf.len() > MAX_FRAME_BYTES {
            return Err(webrtc_util::Error::from(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("tcp relay frame too large: {} bytes", buf.len()),
            )));
        }
        let mut framed = Vec::with_capacity(2 + buf.len());
        framed.extend_from_slice(&(buf.len() as u16).to_be_bytes());
        framed.extend_from_slice(buf);
        let mut w = self.writer.lock().await;
        w.write_all(&framed)
            .await
            .map_err(webrtc_util::Error::from)?;
        Ok(buf.len())
    }

    async fn send_to(&self, buf: &[u8], _target: SocketAddr) -> webrtc_util::Result<usize> {
        self.send(buf).await
    }

    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        Ok(self.local_addr)
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        Some(self.remote_addr)
    }

    async fn close(&self) -> webrtc_util::Result<()> {
        let mut w = self.writer.lock().await;
        let _ = w.shutdown().await;
        Ok(())
    }

    fn as_any(&self) -> &(dyn Any + Send + Sync) {
        self
    }
}

pub struct TcpRelayPath {
    pub conn: Arc<dyn Conn + Send + Sync>,
    pub local: SocketAddr,
    pub peer: SocketAddr,
    pub fingerprint: String,
}

/// Connects to an outer-TCP anti-QoS relay server, completes the `leaseId + ticket`
/// pairing handshake, and returns a `TcpRelayPath` ready for QUIC + media forwarding.
pub async fn connect_tcp_relay(
    relay_addr: &str,
    lease_id: &str,
    ticket: &str,
    role: Role,
    host_fingerprint: Option<&str>,
) -> Result<TcpRelayPath, String> {
    let stream = tokio::time::timeout(HANDSHAKE_TIMEOUT, TcpStream::connect(relay_addr))
        .await
        .map_err(|_| format!("TCP relay connect to {relay_addr} timed out"))?
        .map_err(|e| format!("TCP relay connect to {relay_addr} failed: {e}"))?;

    let _ = stream.set_nodelay(true);
    let local_addr = stream
        .local_addr()
        .map_err(|e| format!("TCP relay local_addr: {e}"))?;
    let remote_addr = stream
        .peer_addr()
        .map_err(|e| format!("TCP relay peer_addr: {e}"))?;

    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::with_capacity(64 * 1024, read_half);

    let hello = RelayHello {
        v: 1,
        lease_id,
        ticket,
        role: role.as_str(),
        fingerprint: host_fingerprint,
    };
    let mut line =
        serde_json::to_vec(&hello).map_err(|e| format!("serialize TCP relay hello: {e}"))?;
    line.push(b'\n');

    tokio::time::timeout(HANDSHAKE_TIMEOUT, write_half.write_all(&line))
        .await
        .map_err(|_| "TCP relay handshake write timed out".to_string())?
        .map_err(|e| format!("TCP relay handshake write failed: {e}"))?;

    let mut ack_line = String::new();
    tokio::time::timeout(Duration::from_secs(22), reader.read_line(&mut ack_line))
        .await
        .map_err(|_| "TCP relay pairing timed out waiting for peer".to_string())?
        .map_err(|e| format!("TCP relay handshake read failed: {e}"))?;

    if ack_line.trim().is_empty() {
        return Err("TCP relay closed connection before handshake ack".to_string());
    }
    let ack: RelayAck = serde_json::from_str(ack_line.trim())
        .map_err(|e| format!("invalid TCP relay ack: {e}"))?;
    if !ack.ok {
        let reason = if ack.error.is_empty() {
            "rejected"
        } else {
            ack.error.as_str()
        };
        return Err(format!("TCP relay handshake rejected: {reason}"));
    }

    let fingerprint = match role {
        Role::Host => host_fingerprint.unwrap_or_default().to_string(),
        Role::Source => ack.peer_fingerprint,
    };

    let conn: Arc<dyn Conn + Send + Sync> = Arc::new(TcpRelayConn::from_split(
        reader,
        write_half,
        local_addr,
        remote_addr,
    ));

    Ok(TcpRelayPath {
        conn,
        local: local_addr,
        peer: remote_addr,
        fingerprint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn tcp_relay_conn_roundtrips_multiple_frames() {
        let ln = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = ln.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (s1, _) = ln.accept().await.unwrap();
            let (s2, _) = ln.accept().await.unwrap();
            let (r1, mut w1) = s1.into_split();
            let (r2, mut w2) = s2.into_split();
            let mut br1 = BufReader::new(r1);
            let mut br2 = BufReader::new(r2);
            let mut l1 = String::new();
            let mut l2 = String::new();
            br1.read_line(&mut l1).await.unwrap();
            br2.read_line(&mut l2).await.unwrap();
            w1.write_all(b"{\"ok\":true,\"peerFingerprint\":\"\"}\n")
                .await
                .unwrap();
            w2.write_all(b"{\"ok\":true,\"peerFingerprint\":\"TESTFP\"}\n")
                .await
                .unwrap();
            let t1 = tokio::spawn(async move {
                let _ = tokio::io::copy(&mut br1, &mut w2).await;
            });
            let t2 = tokio::spawn(async move {
                let _ = tokio::io::copy(&mut br2, &mut w1).await;
            });
            let _ = tokio::join!(t1, t2);
        });

        let addr_str = addr.to_string();
        let (host_res, src_res) = tokio::join!(
            connect_tcp_relay(
                &addr_str,
                "11111111-2222-3333-4444-555555555555",
                "0123456789abcdef0123456789abcdef",
                Role::Host,
                Some("TESTFP"),
            ),
            connect_tcp_relay(
                &addr_str,
                "11111111-2222-3333-4444-555555555555",
                "0123456789abcdef0123456789abcdef",
                Role::Source,
                None,
            )
        );
        let host = host_res.unwrap();
        let src = src_res.unwrap();
        assert_eq!(src.fingerprint, "TESTFP");

        src.conn.send(b"video-shard-1").await.unwrap();
        src.conn.send(b"video-shard-2-longer").await.unwrap();
        let mut buf = [0u8; 2048];
        let n1 = host.conn.recv(&mut buf).await.unwrap();
        assert_eq!(&buf[..n1], b"video-shard-1");
        let n2 = host.conn.recv(&mut buf).await.unwrap();
        assert_eq!(&buf[..n2], b"video-shard-2-longer");

        host.conn.send(b"idr-frame-ack").await.unwrap();
        let n3 = src.conn.recv(&mut buf).await.unwrap();
        assert_eq!(&buf[..n3], b"idr-frame-ack");

        let _ = host.conn.close().await;
        let _ = src.conn.close().await;
        server.abort();
    }
}
