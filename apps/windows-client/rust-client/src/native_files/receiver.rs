use super::protocol::require_token;
use super::session::FileSession;
use super::transport::{accept_tls, configure_socket, is_poll_timeout, receive_file, TransferTiming};
use super::{AUTHORIZATION_TIMEOUT, HANDSHAKE_TIMEOUT, MAX_RECEIVERS, TRANSFER_LIMIT};
use rustls::ServerConfig;
use std::{
    io,
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use zeroize::Zeroizing;

pub(crate) struct FileReceiver {
    pub(super) port: u16,
    pub(super) stopping: Arc<AtomicBool>,
    pub(super) slot_gate: Arc<(Mutex<usize>, Condvar)>,
    pub(super) listener: Option<JoinHandle<()>>,
}

impl FileReceiver {
    pub(crate) fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for FileReceiver {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        self.slot_gate.1.notify_all();
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}

pub(super) struct ReceiverWorker<F, E = fn(String)> {
    pub(super) tls: Arc<ServerConfig>,
    pub(super) stopping: Arc<AtomicBool>,
    pub(super) slot_gate: Arc<(Mutex<usize>, Condvar)>,
    pub(super) inbox: PathBuf,
    pub(super) session: FileSession,
    pub(super) companion_port: u16,
    pub(super) port: u16,
    pub(super) token: Mutex<Zeroizing<String>>,
    pub(super) saved: F,
    pub(super) on_error: E,
}

impl<F, E> ReceiverWorker<F, E>
where
    F: Fn(PathBuf) + Send + Sync + 'static,
    E: Fn(String) + Send + Sync + 'static,
{
    pub(super) fn listen(self, listener: TcpListener) {
        let worker = Arc::new(self);
        while !worker.stopping.load(Ordering::Acquire) {
            {
                let mut count = worker
                    .slot_gate
                    .0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                while *count >= MAX_RECEIVERS && !worker.stopping.load(Ordering::Acquire) {
                    let (next_guard, _) = worker
                        .slot_gate
                        .1
                        .wait_timeout(count, Duration::from_millis(200))
                        .unwrap_or_else(|e| e.into_inner());
                    count = next_guard;
                }
            }
            if worker.stopping.load(Ordering::Acquire) {
                break;
            }
            match listener.accept() {
                Ok((socket, _)) => {
                    {
                        let mut count = worker
                            .slot_gate
                            .0
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        *count += 1;
                    }
                    let receiver = Arc::clone(&worker);
                    if let Err(err) = thread::Builder::new()
                        .name("piulink-file-receiver".into())
                        .spawn(move || receiver.receive(socket))
                    {
                        let mut count = worker
                            .slot_gate
                            .0
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        *count = count.saturating_sub(1);
                        worker.slot_gate.1.notify_one();
                        (worker.on_error)(format!("无法启动文件接收工作线程：{err}"));
                    }
                }
                Err(error) if is_poll_timeout(&error) => continue,
                Err(_) => break,
            }
        }
        worker.stopping.store(true, Ordering::Release);
        worker.slot_gate.1.notify_all();
    }

    fn receive(&self, socket: TcpStream) {
        struct SlotRelease<'a>(&'a (Mutex<usize>, Condvar));
        impl Drop for SlotRelease<'_> {
            fn drop(&mut self) {
                let mut count = self.0 .0.lock().unwrap_or_else(|e| e.into_inner());
                *count = count.saturating_sub(1);
                self.0 .1.notify_one();
            }
        }
        let _slot_release = SlotRelease(&self.slot_gate);

        let timing = TransferTiming::new(&self.stopping, HANDSHAKE_TIMEOUT, Some(TRANSFER_LIMIT));
        let peer_loopback = socket
            .peer_addr()
            .map(|addr| addr.ip().is_loopback())
            .unwrap_or(false);
        match peek_inbound_tls_probe(&socket, &timing) {
            InboundProbe::TlsHandshake => {}
            InboundProbe::Empty => {
                // Port reachability check or immediate disconnect before sending any bytes.
                return;
            }
            InboundProbe::NonTls(first_byte) => {
                eprintln!(
                    "[file-receiver] ignoring non-TLS probe (first_byte=0x{first_byte:02x}, loopback={peer_loopback})"
                );
                return;
            }
            InboundProbe::Error(err) => {
                if !self.stopping.load(Ordering::Acquire) {
                    let msg = format!("文件接收 TLS 握手失败：{err}");
                    crate::settings::record_event_detail("files.receive_failed", &msg);
                    (self.on_error)(msg);
                }
                return;
            }
        }
        let tls = match accept_tls(socket, Arc::clone(&self.tls), &timing) {
            Ok(tls) => tls,
            Err(err) => {
                if !self.stopping.load(Ordering::Acquire) {
                    let msg = format!("文件接收 TLS 握手失败：{err}");
                    crate::settings::record_event_detail("files.receive_failed", &msg);
                    (self.on_error)(msg);
                }
                return;
            }
        };
        timing.set_idle(HANDSHAKE_TIMEOUT);
        if let Err(err) = receive_file(
            tls,
            &self.inbox,
            &self.session.device_id,
            |wire| self.authenticate(wire, &timing),
            &timing,
            &self.saved,
        ) {
            if !self.stopping.load(Ordering::Acquire) {
                let msg = format!("接收文件失败：{err}");
                crate::settings::record_event_detail("files.receive_failed", &msg);
                (self.on_error)(msg);
            }
        }
    }

    fn authenticate(&self, wire: &[u8], timing: &TransferTiming<'_>) -> io::Result<()> {
        let mut token = self.token.lock().map_err(|_| io::ErrorKind::BrokenPipe)?;
        timing.check_alive()?;
        if require_token(wire, &token).is_ok() {
            return Ok(());
        }

        // Only the already pinned TLS peer can reach this step. Ask the same
        // Host for its current token, then require the incoming token to match it.
        timing.set_idle(AUTHORIZATION_TIMEOUT);
        *token = self
            .session
            .bind_receiver(self.companion_port, self.port, &self.stopping)
            .map_err(|_| io::ErrorKind::PermissionDenied)?;
        require_token(wire, &token)
    }
}

#[derive(Debug)]
enum InboundProbe {
    TlsHandshake,
    Empty,
    NonTls(u8),
    Error(io::Error),
}

const TLS_RECORD_HANDSHAKE: u8 = 0x16;

fn classify_inbound_probe(res: io::Result<usize>, first_byte: u8) -> InboundProbe {
    match res {
        Ok(0) => InboundProbe::Empty,
        Ok(_) if first_byte == TLS_RECORD_HANDSHAKE => InboundProbe::TlsHandshake,
        Ok(_) => InboundProbe::NonTls(first_byte),
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::BrokenPipe
            ) =>
        {
            InboundProbe::Empty
        }
        Err(err) => InboundProbe::Error(err),
    }
}

fn peek_inbound_tls_probe(socket: &TcpStream, timing: &TransferTiming<'_>) -> InboundProbe {
    if let Err(err) = configure_socket(socket) {
        return InboundProbe::Error(err);
    }
    let mut byte = [0u8; 1];
    loop {
        if let Err(err) = timing.check_alive() {
            return InboundProbe::Error(err);
        }
        match socket.peek(&mut byte) {
            Err(err) if is_poll_timeout(&err) => continue,
            res => return classify_inbound_probe(res, byte[0]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::Ipv4Addr;

    #[test]
    fn classify_inbound_probe_filters_empty_and_non_tls_connections() {
        assert!(matches!(
            classify_inbound_probe(Ok(1), 0x16),
            InboundProbe::TlsHandshake
        ));
        assert!(matches!(
            classify_inbound_probe(Ok(0), 0),
            InboundProbe::Empty
        ));
        assert!(matches!(
            classify_inbound_probe(Err(io::ErrorKind::ConnectionReset.into()), 0),
            InboundProbe::Empty
        ));
        assert!(matches!(
            classify_inbound_probe(Ok(1), b'G'),
            InboundProbe::NonTls(b'G')
        ));
    }

    #[test]
    fn peek_inbound_tls_probe_distinguishes_empty_plaintext_and_tls() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let stopping = AtomicBool::new(false);

        // 1. Empty TCP probe (connect + immediate close) -> Empty
        let t1 = thread::spawn(move || {
            let _stream = TcpStream::connect(addr).unwrap();
        });
        let (sock1, _) = listener.accept().unwrap();
        let timing1 = TransferTiming::new(&stopping, Duration::from_secs(2), None);
        assert!(matches!(
            peek_inbound_tls_probe(&sock1, &timing1),
            InboundProbe::Empty
        ));
        t1.join().unwrap();

        // 2. Plaintext HTTP probe -> NonTls(b'G')
        let t2 = thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap();
        });
        let (sock2, _) = listener.accept().unwrap();
        let timing2 = TransferTiming::new(&stopping, Duration::from_secs(2), None);
        assert!(matches!(
            peek_inbound_tls_probe(&sock2, &timing2),
            InboundProbe::NonTls(b'G')
        ));
        t2.join().unwrap();

        // 3. TLS ClientHello record (starts with 0x16) -> TlsHandshake
        let t3 = thread::spawn(move || {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream.write_all(&[0x16, 0x03, 0x01, 0x00, 0x05]).unwrap();
        });
        let (sock3, _) = listener.accept().unwrap();
        let timing3 = TransferTiming::new(&stopping, Duration::from_secs(2), None);
        assert!(matches!(
            peek_inbound_tls_probe(&sock3, &timing3),
            InboundProbe::TlsHandshake
        ));
        t3.join().unwrap();
    }
}
