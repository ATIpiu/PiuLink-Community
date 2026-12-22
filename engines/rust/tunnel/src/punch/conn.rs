use super::{FrameKind, PunchCrypto, PunchFrame, PUNCH_FRAME_LEN, PUNCH_MAGIC};
use crate::{
    stun::STUN_MAGIC_COOKIE,
    transport::UdpSocketLike,
    upnp::UpnpLease,
};
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, Mutex as AsyncMutex},
    task::JoinHandle,
};
use webrtc_util::Conn;

pub struct Path {
    pub connection: Arc<dyn Conn + Send + Sync>,
    pub local: SocketAddr,
    pub peer: SocketAddr,
    pub fingerprint: String,
    pub _upnp_lease: Option<UpnpLease>,
}

pub enum RendezvousOutcome {
    Connected(Path),
    FallbackToV2,
}

pub(super) struct PunchedConn {
    pub(super) sock: Arc<dyn UdpSocketLike>,
    pub(super) local: SocketAddr,
    pub(super) peer: SocketAddr,
    pub(super) crypto: PunchCrypto,
    pub(super) created_at: Instant,
    pub(super) tx_lock: AsyncMutex<()>,
}

#[async_trait::async_trait]
impl Conn for PunchedConn {
    async fn connect(&self, _addr: SocketAddr) -> webrtc_util::Result<()> {
        Ok(())
    }

    async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
        loop {
            let (n, src) = match self.sock.recv_from(buf).await {
                Ok(pair) => pair,
                Err(err) => match crate::net_iface::classify_udp_recv_error(&err) {
                    crate::net_iface::UdpRecvErrorClass::Transient => continue,
                    crate::net_iface::UdpRecvErrorClass::NetworkDown => {
                        tokio::time::sleep(crate::net_iface::UDP_RECV_NETWORK_DOWN_BACKOFF).await;
                        continue;
                    }
                    crate::net_iface::UdpRecvErrorClass::Fatal => return Err(err.into()),
                },
            };
            if src != self.peer || n == 0 {
                continue;
            }
            if n == PUNCH_FRAME_LEN && buf[0..4] == PUNCH_MAGIC {
                if let Some(frame) = PunchFrame::decode(&buf[..PUNCH_FRAME_LEN], &self.crypto) {
                    if frame.kind == FrameKind::Confirm
                        && self.created_at.elapsed() < Duration::from_secs(3)
                    {
                        let ack = PunchFrame {
                            kind: FrameKind::ConfirmAck,
                            stage: frame.stage,
                            flags: 0,
                            tx_id: frame.tx_id,
                            cand_id: frame.cand_id,
                            send_ts_ms: frame.send_ts_ms,
                        };
                        let _ = self.sock.send_to(&ack.encode(&self.crypto), src).await;
                    }
                }
                continue;
            }
            if n >= 20 && buf[0] <= 0x03 && buf[4..8] == STUN_MAGIC_COOKIE {
                continue;
            }
            return Ok(n);
        }
    }

    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        let n = self.recv(buf).await?;
        Ok((n, self.peer))
    }

    async fn send(&self, buf: &[u8]) -> webrtc_util::Result<usize> {
        let _g = self.tx_lock.lock().await;
        Ok(self.sock.send_to(buf, self.peer).await?)
    }

    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> webrtc_util::Result<usize> {
        let _g = self.tx_lock.lock().await;
        Ok(self.sock.send_to(buf, target).await?)
    }

    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        Ok(self.local)
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        Some(self.peer)
    }

    async fn close(&self) -> webrtc_util::Result<()> {
        Ok(())
    }

    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

pub(super) enum IncomingPacket {
    Punch {
        sock_idx: usize,
        src: SocketAddr,
        frame: PunchFrame,
    },
}

pub(super) struct SocketEntry {
    pub(super) sock: Arc<dyn UdpSocketLike>,
    local: SocketAddr,
    reader: JoinHandle<()>,
}

pub(super) struct SocketPool {
    pub(super) entries: Vec<SocketEntry>,
    pub(super) crypto: PunchCrypto,
    tx: mpsc::UnboundedSender<IncomingPacket>,
}

impl SocketPool {
    pub(super) fn new(crypto: PunchCrypto, tx: mpsc::UnboundedSender<IncomingPacket>) -> Self {
        Self {
            entries: Vec::new(),
            crypto,
            tx,
        }
    }

    pub(super) fn add(&mut self, sock: Arc<dyn UdpSocketLike>, local: SocketAddr) -> usize {
        let idx = self.entries.len();
        let reader_sock = sock.clone();
        let tx = self.tx.clone();
        let crypto = self.crypto.clone();
        let reader = tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            loop {
                match reader_sock.recv_from(&mut buf).await {
                    Ok((n, src)) => {
                        if n == PUNCH_FRAME_LEN && buf[0..4] == PUNCH_MAGIC {
                            if let Some(frame) = PunchFrame::decode(&buf[..n], &crypto) {
                                if tx
                                    .send(IncomingPacket::Punch {
                                        sock_idx: idx,
                                        src,
                                        frame,
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }
                    }
                    Err(err) => match crate::net_iface::classify_udp_recv_error(&err) {
                        crate::net_iface::UdpRecvErrorClass::Transient => continue,
                        crate::net_iface::UdpRecvErrorClass::NetworkDown => {
                            tokio::time::sleep(crate::net_iface::UDP_RECV_NETWORK_DOWN_BACKOFF)
                                .await;
                            continue;
                        }
                        crate::net_iface::UdpRecvErrorClass::Fatal => break,
                    },
                }
            }
        });
        self.entries.push(SocketEntry {
            sock,
            local,
            reader,
        });
        idx
    }

    pub(super) async fn close_all_except(&mut self, winner_idx: Option<usize>) -> Option<(Arc<dyn UdpSocketLike>, SocketAddr)> {
        let mut winner = None;
        for (idx, entry) in self.entries.drain(..).enumerate() {
            entry.reader.abort();
            let _ = entry.reader.await;
            if winner_idx == Some(idx) {
                winner = Some((entry.sock, entry.local));
            }
        }
        winner
    }
}

impl Drop for SocketPool {
    fn drop(&mut self) {
        for entry in self.entries.drain(..) {
            entry.reader.abort();
        }
    }
}

