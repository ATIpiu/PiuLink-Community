use super::protocol::require_token;
use super::session::FileSession;
use super::transport::{accept_tls, is_poll_timeout, receive_file, TransferTiming};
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
