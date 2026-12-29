use super::{FrameKind, PunchCrypto, PunchFrame, PUNCH_FRAME_LEN, PUNCH_MAGIC};
use crate::{
    stun::STUN_MAGIC_COOKIE,
    transport::UdpSocketLike,
    upnp::UpnpLease,
};
use std::{
    collections::VecDeque,
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, RwLock,
    },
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

pub(crate) struct PunchedConn {
    pub(super) sock: Arc<dyn UdpSocketLike>,
    pub(super) local: SocketAddr,
    pub(super) peer: Arc<RwLock<SocketAddr>>,
    pub(super) peer_locked: AtomicBool,
    pub(super) crypto: PunchCrypto,
    pub(super) created_at: Instant,
    pub(super) tx_lock: AsyncMutex<()>,
    pub(super) buffered: AsyncMutex<VecDeque<(Vec<u8>, SocketAddr)>>,
}

impl PunchedConn {
    pub(crate) fn peer_handle(&self) -> Arc<RwLock<SocketAddr>> {
        self.peer.clone()
    }

    pub(crate) fn current_peer(&self) -> SocketAddr {
        *self.peer.read().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn update_peer(&self, new_peer: SocketAddr) {
        if new_peer.port() == 0 || new_peer.is_ipv4() != self.local.is_ipv4() {
            return;
        }
        let mut guard = self.peer.write().unwrap_or_else(|e| e.into_inner());
        if *guard != new_peer {
            *guard = new_peer;
        }
    }
}

pub(super) fn is_likely_quic_or_raw(buf: &[u8]) -> bool {
    if buf.len() < 16 {
        return false;
    }
    if buf.len() >= 20 && buf[0] <= 0x03 && buf[4..8] == STUN_MAGIC_COOKIE {
        return false;
    }
    // Accept QUIC (0x40 fixed bit), RawUDP (legacy 0x21 or WebRTC SRTP 0x80 0x60),
    // and DTLS-framed QUIC (0x17 0xfe 0xfd).
    (buf[0] & 0x40) != 0
        || crate::raw::is_raw_wire(buf)
        || crate::is_dtls_wrapped_quic(buf)
}

#[async_trait::async_trait]
impl Conn for PunchedConn {
    async fn connect(&self, _addr: SocketAddr) -> webrtc_util::Result<()> {
        Ok(())
    }

    async fn recv(&self, buf: &mut [u8]) -> webrtc_util::Result<usize> {
        let (n, _) = self.recv_from(buf).await?;
        Ok(n)
    }

    async fn recv_from(&self, buf: &mut [u8]) -> webrtc_util::Result<(usize, SocketAddr)> {
        {
            let mut q = self.buffered.lock().await;
            if let Some((pkt, src)) = q.pop_front() {
                if is_likely_quic_or_raw(&pkt) {
                    self.peer_locked.store(true, Ordering::Release);
                }
                let n = pkt.len().min(buf.len());
                buf[..n].copy_from_slice(&pkt[..n]);
                return Ok((n, src));
            }
        }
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
            if n == 0 || src.is_ipv4() != self.local.is_ipv4() {
                continue;
            }
            if n == PUNCH_FRAME_LEN && buf[0..4] == PUNCH_MAGIC {
                if let Some(frame) = PunchFrame::decode(&buf[..PUNCH_FRAME_LEN], &self.crypto) {
                    if frame.kind == FrameKind::Confirm
                        && self.created_at.elapsed() < Duration::from_secs(3)
                    {
                        if !self.peer_locked.load(Ordering::Acquire) {
                            self.update_peer(src);
                        }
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
            if is_likely_quic_or_raw(&buf[..n]) {
                self.peer_locked.store(true, Ordering::Release);
            }
            // Allow packets from any peer address of the same IP family so upper layers
            // (quinn QUIC with Connection ID + TLS 1.3 and raw::Receiver with AES-256-GCM)
            // can authenticate them and seamlessly migrate across NAT rebinding.
            return Ok((n, src));
        }
    }

    async fn send(&self, buf: &[u8]) -> webrtc_util::Result<usize> {
        let peer = self.current_peer();
        let _g = self.tx_lock.lock().await;
        Ok(self.sock.send_to(buf, peer).await?)
    }

    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> webrtc_util::Result<usize> {
        let _g = self.tx_lock.lock().await;
        Ok(self.sock.send_to(buf, target).await?)
    }

    fn local_addr(&self) -> webrtc_util::Result<SocketAddr> {
        Ok(self.local)
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        Some(self.current_peer())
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
    Data {
        sock_idx: usize,
        src: SocketAddr,
        payload: Vec<u8>,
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
                        } else if is_likely_quic_or_raw(&buf[..n]) {
                            if tx
                                .send(IncomingPacket::Data {
                                    sock_idx: idx,
                                    src,
                                    payload: buf[..n].to_vec(),
                                })
                                .is_err()
                            {
                                break;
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

