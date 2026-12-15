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
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use zeroize::Zeroizing;

pub(crate) struct FileReceiver {
    pub(super) port: u16,
    pub(super) stopping: Arc<AtomicBool>,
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
        if let Some(listener) = self.listener.take() {
            let _ = listener.join();
        }
    }
}

pub(super) struct ReceiverWorker<F> {
    pub(super) tls: Arc<ServerConfig>,
    pub(super) stopping: Arc<AtomicBool>,
    pub(super) inbox: PathBuf,
    pub(super) session: FileSession,
    pub(super) companion_port: u16,
    pub(super) port: u16,
    pub(super) token: Mutex<Zeroizing<String>>,
    pub(super) saved: F,
}

impl<F: Fn(PathBuf) + Send + Sync + 'static> ReceiverWorker<F> {
    pub(super) fn listen(self, listener: TcpListener) {
        let worker = Arc::new(self);
        let mut active = Vec::<JoinHandle<()>>::with_capacity(MAX_RECEIVERS);
        while !worker.stopping.load(Ordering::Acquire) {
            active.retain(|task| !task.is_finished());
            if active.len() >= MAX_RECEIVERS {
                thread::sleep(Duration::from_millis(50));
                continue;
            }
            match listener.accept() {
                Ok((socket, _)) => {
                    let receiver = Arc::clone(&worker);
                    if let Ok(task) = thread::Builder::new()
                        .name("piulink-file-receiver".into())
                        .spawn(move || receiver.receive(socket))
                    {
                        active.push(task);
                    }
                }
                Err(error) if is_poll_timeout(&error) => thread::sleep(Duration::from_millis(50)),
                Err(_) => break,
            }
        }
        worker.stopping.store(true, Ordering::Release);
    }

    fn receive(&self, socket: TcpStream) {
        let timing = TransferTiming::new(&self.stopping, HANDSHAKE_TIMEOUT, Some(TRANSFER_LIMIT));
        let Ok(tls) = accept_tls(socket, Arc::clone(&self.tls), &timing) else {
            return;
        };
        timing.set_idle(HANDSHAKE_TIMEOUT);
        let _ = receive_file(
            tls,
            &self.inbox,
            &self.session.device_id,
            |wire| self.authenticate(wire, &timing),
            &timing,
            &self.saved,
        );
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
