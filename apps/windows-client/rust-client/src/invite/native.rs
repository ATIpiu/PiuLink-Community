use super::{forward::Forwarders, ice, quic, raw};
use crate::native_files::FileRoute;
use std::{
    net::Ipv4Addr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc as asynchronous, oneshot};
use webrtc_util::Conn;
use zeroize::Zeroizing;

const DEADLINE: Duration = Duration::from_secs(30);
const STARTUP_POLL: Duration = Duration::from_millis(50);
const QUIC_QUEUE: usize = 512;
const MEDIA_QUEUE: usize = 2048;

pub(super) enum Failure {
    Cancelled,
    Negotiation,
}

struct Config {
    service_base: String,
    lease_id: String,
    ticket: Zeroizing<String>,
    secret: Zeroizing<[u8; 32]>,
    address: Ipv4Addr,
}

pub(super) struct Tunnel {
    address: Ipv4Addr,
    file_route: FileRoute,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
    ended: Arc<AtomicBool>,
}

impl Tunnel {
    pub(super) fn start(
        service_base: &str,
        lease_id: &str,
        ticket: &str,
        secret: &[u8; 32],
        address: Ipv4Addr,
        cancelled: &AtomicBool,
    ) -> Result<Self, Failure> {
        let config = Config {
            service_base: service_base.into(),
            lease_id: lease_id.into(),
            ticket: Zeroizing::new(ticket.into()),
            secret: Zeroizing::new(*secret),
            address,
        };
        let (ready, result) = mpsc::channel();
        let (stop, stopping) = oneshot::channel();
        let ended = Arc::new(AtomicBool::new(false));
        let worker_ended = ended.clone();
        let thread = thread::Builder::new()
            .name("piulink-invite".into())
            .spawn(move || run(config, ready, stopping, worker_ended))
            .map_err(|_| Failure::Negotiation)?;
        let deadline = Instant::now() + DEADLINE + Duration::from_secs(1);
        let route = loop {
            if cancelled.load(Ordering::Acquire) || Instant::now() >= deadline {
                let _ = stop.send(());
                let _ = thread.join();
                return Err(if cancelled.load(Ordering::Acquire) {
                    Failure::Cancelled
                } else {
                    Failure::Negotiation
                });
            }
            match result.recv_timeout(STARTUP_POLL) {
                Ok(Some(route)) => break route,
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = thread.join();
                    return Err(Failure::Negotiation);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        };
        Ok(Self {
            address,
            file_route: route,
            stop: Some(stop),
            thread: Some(thread),
            ended,
        })
    }

    pub(super) fn address(&self) -> Ipv4Addr {
        self.address
    }

    pub(super) fn is_live(&self) -> bool {
        !self.ended.load(Ordering::Acquire)
    }

    pub(super) fn file_route(&self) -> Option<FileRoute> {
        self.is_live().then_some(self.file_route)
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}

fn run(
    config: Config,
    ready: mpsc::Sender<Option<FileRoute>>,
    mut stopping: oneshot::Receiver<()>,
    ended: Arc<AtomicBool>,
) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        let _ = ready.send(None);
        ended.store(true, Ordering::Release);
        return;
    };
    runtime.block_on(async {
        let terminating = Arc::new(AtomicBool::new(false));
        let prepared = tokio::select! {
            _ = &mut stopping => None,
            result = tokio::time::timeout(DEADLINE, establish(&config, terminating.clone())) => result.ok().and_then(Result::ok),
        };
        terminating.store(true, Ordering::Release);
        if let Some(session) = prepared {
            let _ = ready.send(Some(session.file_route));
            tokio::select! {
                _ = &mut stopping => {},
                _ = session.connection.closed() => {},
                _ = session.from_ice => {},
                _ = session.to_ice => {},
            }
            session.connection.close(0u32.into(), b"closed");
            let _ = tokio::time::timeout(Duration::from_millis(300), session.path.close()).await;
        } else {
            let _ = ready.send(None);
        }
        ended.store(true, Ordering::Release);
    });
    runtime.shutdown_timeout(Duration::from_millis(200));
}

struct Session {
    path: webrtc_ice::agent::Agent,
    // The endpoint owns the QUIC driver and is kept for every forwarded stream.
    _endpoint: quinn::Endpoint,
    connection: quinn::Connection,
    file_route: FileRoute,
    from_ice: tokio::task::JoinHandle<()>,
    to_ice: tokio::task::JoinHandle<()>,
}

async fn establish(config: &Config, stopping: Arc<AtomicBool>) -> Result<Session, ()> {
    let path = ice::connect(
        &config.service_base,
        &config.lease_id,
        &config.ticket,
        &config.secret,
        stopping,
    )
    .await?;
    let (quic_in, quic_recv) = asynchronous::channel(QUIC_QUEUE);
    let (quic_send, quic_out) = asynchronous::channel(QUIC_QUEUE);
    let (raw_in, raw_recv) = asynchronous::channel(MEDIA_QUEUE);
    let (raw_send, raw_out) = asynchronous::channel(MEDIA_QUEUE);
    let from_ice = tokio::spawn(read_ice(path.connection.clone(), quic_in, raw_in));
    let to_ice = tokio::spawn(write_ice(path.connection, quic_out, raw_out));
    let socket = quic::Socket::new(path.local, path.peer, quic_send, quic_recv);
    let result = async {
        let (endpoint, connection) = tokio::time::timeout(
            Duration::from_secs(8),
            quic::connect(socket, &path.fingerprint),
        )
        .await
        .map_err(|_| ())??;
        let reverse = quic::authenticate(
            &connection,
            &config.lease_id,
            &path.fingerprint,
            &config.secret,
        )
        .await?;
        let forwarders = Forwarders::bind(config.address).await.map_err(|_| ())?;
        let file_route = FileRoute {
            port: forwarders.file_port,
            can_receive: reverse,
        };
        let (sender, receiver) = raw::source(&config.secret, &config.lease_id);
        forwarders.start(&connection, reverse, sender, receiver, raw_recv, raw_send);
        Ok::<_, ()>((endpoint, connection, file_route))
    }
    .await;
    let (endpoint, connection, file_route) = match result {
        Ok(session) => session,
        Err(()) => {
            from_ice.abort();
            to_ice.abort();
            let _ = path.agent.close().await;
            return Err(());
        }
    };
    Ok(Session {
        path: path.agent,
        _endpoint: endpoint,
        connection,
        file_route,
        from_ice,
        to_ice,
    })
}

async fn read_ice(
    conn: Arc<dyn Conn + Send + Sync>,
    quic: asynchronous::Sender<Vec<u8>>,
    media: asynchronous::Sender<Vec<u8>>,
) {
    let mut bytes = vec![0; 65_535];
    while let Ok(length) = conn.recv(&mut bytes).await {
        if length == 0 {
            continue;
        }
        let bytes = &bytes[..length];
        let target = if bytes[0] == raw::MAGIC {
            &media
        } else {
            &quic
        };
        if let Ok(permit) = target.try_reserve() {
            permit.send(bytes.to_vec());
        }
    }
}

async fn write_ice(
    conn: Arc<dyn Conn + Send + Sync>,
    mut quic: asynchronous::Receiver<Vec<u8>>,
    mut media: asynchronous::Receiver<Vec<u8>>,
) {
    loop {
        let packet = tokio::select! {
            packet = quic.recv() => packet,
            packet = media.recv() => packet,
        };
        let Some(packet) = packet else {
            break;
        };
        if conn.send(&packet).await.is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "run against TestRustClientNativeInteropFixture from packages/direct-tunnel"]
    async fn native_ice_quic_interop() {
        let endpoint = std::env::var("PIULINK_INTEROP_ENDPOINT").expect("local Go wire fixture");
        let uri = ureq::http::Uri::try_from(&endpoint).unwrap();
        assert_eq!(uri.scheme_str(), Some("http"));
        assert_eq!(uri.host(), Some("127.0.0.1"));
        let lease = "8e8c6ab5578a440691af4974066c019";
        let secret: [u8; 32] = std::array::from_fn(|i| 17 + i as u8);
        let stop = Arc::new(AtomicBool::new(false));
        let combined = async {
            let path = ice::connect(
                &endpoint,
                lease,
                "rust-source-fixture",
                &secret,
                stop.clone(),
            )
            .await
            .expect("Go to Rust ICE nomination");
            let (quic_in, quic_recv) = asynchronous::channel(QUIC_QUEUE);
            let (quic_send, quic_out) = asynchronous::channel(QUIC_QUEUE);
            let (raw_in, mut raw_recv) = asynchronous::channel(MEDIA_QUEUE);
            let (raw_send, raw_out) = asynchronous::channel(MEDIA_QUEUE);
            let from_ice = tokio::spawn(read_ice(path.connection.clone(), quic_in, raw_in));
            let to_ice = tokio::spawn(write_ice(path.connection, quic_out, raw_out));
            let socket = quic::Socket::new(path.local, path.peer, quic_send, quic_recv);
            let (_endpoint, connection) = quic::connect(socket, &path.fingerprint)
                .await
                .expect("pinned QUIC handshake");
            assert!(
                quic::authenticate(&connection, lease, &path.fingerprint, &secret)
                    .await
                    .expect("lease authentication")
            );
            let (mut send, mut receive) = connection.open_bi().await.unwrap();
            send.write_all(b"PT\x01\xbb\x8cPING").await.unwrap();
            let mut reply = [0; 4];
            receive.read_exact(&mut reply).await.unwrap();
            assert_eq!(&reply, b"PONG");
            let (sender, mut receiver) = raw::source(&secret, lease);
            let expected = vec![82; 7600];
            for packet in sender.encode(47998, &expected).unwrap() {
                raw_send.send(packet).await.unwrap();
            }
            let (port, decoded) = loop {
                let Some(packet) = raw_recv.recv().await else {
                    panic!("missing Go reverse UDP media");
                };
                if let Some(payload) = receiver.decode(&packet) {
                    break payload;
                }
            };
            assert_eq!(port, 47998);
            assert_eq!(decoded, expected);
            send.write_all(b"DONE").await.unwrap();
            send.finish().unwrap();
            // Ensure the fixture received DONE before tearing down the path.
            let _ = receive.read_to_end(0).await;
            connection.close(0u32.into(), b"fixture complete");
            from_ice.abort();
            to_ice.abort();
            path.agent.close().await.unwrap();
        };
        let result = tokio::time::timeout(Duration::from_secs(27), combined).await;
        stop.store(true, Ordering::Release);
        result.expect("cross-implementation fixture deadline");
    }
}
