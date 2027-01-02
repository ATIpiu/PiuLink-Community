use super::{
    disk::DiskReservation,
    protocol::{check_active, Header, PayloadKind, TransferSocket, BUFFER, HANDSHAKE, IDLE, TOTAL},
    tls::{peer_certificate, PairedFilePeers, ServerTls},
};
use crate::{enrollment_transport::local_route, listener::HostAddress, network};
use anyhow::{bail, ensure, Context, Result};
use piulink_file_transfer::{unpack_directory_with_commit, validate_directory_name};
use rustls::{
    crypto::ring,
    server::NoServerSessionStorage,
    ServerConfig, ServerConnection, StreamOwned,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tempfile::{Builder as TempBuilder, NamedTempFile};
use zeroize::Zeroizing;

pub(crate) struct Receiver {
    stopped: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    local: SocketAddr,
}

impl Receiver {
    pub(crate) fn start(
        bind: SocketAddr,
        inbox: PathBuf,
        tls: impl Fn() -> Result<ServerTls> + Send + Sync + 'static,
        authorize: impl Fn(&[u8], &str, &str) -> bool + Send + Sync + 'static,
    ) -> Result<Self> {
        let listener = network::listen(bind, 128).context("file transfer listener")?;
        listener.set_nonblocking(true)?;
        let local = listener.local_addr()?;
        let stopped = Arc::new(AtomicBool::new(false));
        let worker_stopped = stopped.clone();
        let callbacks = Arc::new((inbox, tls, authorize));
        let worker = thread::Builder::new()
            .name("piulink-files".into())
            .spawn(move || {
                let mut clients: Vec<(HostAddress, JoinHandle<()>)> = Vec::new();
                while !worker_stopped.load(Ordering::Acquire) {
                    let mut index = 0;
                    while index < clients.len() {
                        if clients[index].1.is_finished() {
                            let _ = clients.swap_remove(index).1.join();
                        } else {
                            index += 1;
                        }
                    }
                    if let Ok((socket, peer)) = listener.accept() {
                        let peer = HostAddress::from(peer);
                        let allowed = socket
                            .local_addr()
                            .is_ok_and(|local| local_route(HostAddress::from(local), peer));
                        if allowed
                            && clients.len() < 8
                            && clients
                                .iter()
                                .filter(|(address, _)| *address == peer)
                                .count()
                                < 2
                        {
                            let callbacks = callbacks.clone();
                            let stopped = worker_stopped.clone();
                            match thread::Builder::new()
                                .name("piulink-file-receive".into())
                                .spawn(move || {
                                    let (inbox, tls, authorize) = &*callbacks;
                                    if let Err(error) =
                                        handle_receive(socket, inbox, tls, authorize, &stopped)
                                    {
                                        eprintln!("File transfer receive session failed: {error:#}");
                                    }
                                }) {
                                Ok(worker) => clients.push((peer, worker)),
                                Err(error) => {
                                    eprintln!("Failed to spawn file transfer receive worker: {error}");
                                }
                            }
                        }
                    } else {
                        thread::sleep(Duration::from_millis(20));
                    }
                }
                for (_, client) in clients {
                    let _ = client.join();
                }
            })?;
        Ok(Self {
            stopped,
            worker: Some(worker),
            local,
        })
    }

    pub(crate) fn local_addr(&self) -> SocketAddr {
        self.local
    }

    pub(crate) fn stop_token(&self) -> Arc<AtomicBool> {
        self.stopped.clone()
    }

    pub(crate) fn request_stop(&self) {
        self.stopped.store(true, Ordering::Release);
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.request_stop();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn handle_receive(
    socket: TcpStream,
    inbox: &Path,
    tls: impl Fn() -> Result<ServerTls>,
    authorize: impl Fn(&[u8], &str, &str) -> bool,
    stopped: &AtomicBool,
) -> Result<()> {
    let total = Instant::now() + TOTAL;
    let (tls, paired) = tls()?;
    // Transfer uses both halves of the existing paired identities. The Host
    // certificate may have serverAuth EKU only, so verify the exact paired DER
    // and TLS CertificateVerify signature as Windows does for TLS-v2 transfer.
    let provider = Arc::new(ring::default_provider());
    let verifier = PairedFilePeers {
        certificates: paired,
        algorithms: provider.signature_verification_algorithms,
    };
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_client_cert_verifier(Arc::new(verifier))
        .with_cert_resolver(tls.cert_resolver.clone());
    config.session_storage = Arc::new(NoServerSessionStorage {});
    config.send_tls13_tickets = 0;
    let mut socket = TransferSocket::new(socket, stopped, None, total)?;
    let mut connection = ServerConnection::new(Arc::new(config))?;
    while connection.is_handshaking() {
        connection.complete_io(&mut socket)?;
    }
    let certificate = peer_certificate(connection.peer_certificates())?.to_vec();
    let mut stream = StreamOwned::new(connection, socket);
    stream.sock.deadline(HANDSHAKE);
    let result = receive_file(&mut stream, inbox, &certificate, authorize, stopped, total);
    stream.sock.deadline(Duration::from_secs(5));
    if result.is_err() {
        let _ = stream.write_all(&[0]);
        let _ = stream.flush();
    } else {
        stream.write_all(&[1])?;
        stream.flush()?;
    }
    result
}

fn receive_file(
    stream: &mut StreamOwned<ServerConnection, TransferSocket<'_>>,
    inbox: &Path,
    cert: &[u8],
    authorize: impl Fn(&[u8], &str, &str) -> bool,
    stopped: &AtomicBool,
    total: Instant,
) -> Result<()> {
    let header = Header::read(stream)?;
    let mut fields = Zeroizing::new(vec![0; header.device + header.token + header.name]);
    stream.read_exact(&mut fields)?;
    let (device, fields) = fields.split_at(header.device);
    let (token, name) = fields.split_at(header.token);
    let (device, token) = (std::str::from_utf8(device)?, std::str::from_utf8(token)?);
    ensure!(
        authorize(cert, device, token),
        "file transfer authorization rejected"
    );
    let name = std::str::from_utf8(name)?;
    if header.kind == PayloadKind::Directory {
        validate_directory_name(name).context("invalid directory name")?;
    }
    check_active(stopped, total)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(inbox)
        .context("cannot create file inbox")?;
    ensure!(fs::symlink_metadata(inbox)?.is_dir(), "invalid file inbox");
    let reserve = if header.kind == PayloadKind::Directory {
        header.size.saturating_mul(2)
    } else {
        header.size
    };
    let _disk_guard = DiskReservation::acquire(inbox, reserve)?;
    let mut temporary = TempBuilder::new()
        .prefix(".piulink-")
        .suffix(".tmp")
        .tempfile_in(inbox)?;
    let mut hash = Sha256::new();
    let mut remaining = header.size;
    let mut buffer = vec![0; BUFFER];
    let mut last_auth_check = Instant::now();
    while remaining > 0 {
        stream.sock.deadline(IDLE);
        let length = remaining.min(BUFFER as u64) as usize;
        let count = stream.read(&mut buffer[..length])?;
        ensure!(count != 0, "file transfer interrupted");
        if last_auth_check.elapsed() >= Duration::from_millis(200) {
            check_active(stopped, total)?;
            ensure!(
                authorize(cert, device, token),
                "file transfer authorization revoked"
            );
            last_auth_check = Instant::now();
        }
        temporary.write_all(&buffer[..count])?;
        if header.kind == PayloadKind::File {
            hash.update(&buffer[..count]);
        }
        remaining -= count as u64;
    }
    temporary.as_file().sync_all()?;
    check_active(stopped, total)?;
    ensure!(
        authorize(cert, device, token),
        "file transfer authorization revoked"
    );
    if header.kind == PayloadKind::Directory {
        unpack_directory_with_commit(
            temporary.path(),
            inbox,
            name,
            || check_active(stopped, total).is_ok(),
            || authorize(cert, device, token),
        )?;
        return Ok(());
    }
    commit_unique(
        temporary,
        inbox,
        &safe_name(name),
        header.size,
        hash.finalize().into(),
        stopped,
        total,
        || authorize(cert, device, token),
    )
}

/// Companion HTTP uploads use the paired receiver's inbox and atomic, non-clobbering commit.
pub(crate) fn receive_inbox_upload(
    stream: &mut impl Read,
    inbox: &Path,
    name: &str,
    size: u64,
    stopped: &AtomicBool,
    deadline: Instant,
    authorized: impl Fn() -> bool,
) -> Result<()> {
    ensure!(size <= super::protocol::MAX_BYTES, "upload exceeds receiver limit");
    ensure!(authorized(), "upload not authorized");
    check_active(stopped, deadline)?;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(inbox)?;
    ensure!(fs::symlink_metadata(inbox)?.is_dir(), "invalid file inbox");
    let _reservation = DiskReservation::acquire(inbox, size)?;
    let mut file = TempBuilder::new().prefix(".piulink-").suffix(".tmp").tempfile_in(inbox)?;
    let mut hash = Sha256::new();
    let mut left = size;
    let mut buffer = vec![0; BUFFER];
    let mut checked = Instant::now();
    while left > 0 {
        check_active(stopped, deadline)?;
        if checked.elapsed() >= Duration::from_millis(200) {
            ensure!(authorized(), "upload authorization revoked");
            checked = Instant::now();
        }
        let n = stream.read(&mut buffer[..left.min(BUFFER as u64) as usize])?;
        ensure!(n > 0, "incomplete inbox upload");
        file.write_all(&buffer[..n])?;
        hash.update(&buffer[..n]);
        left -= n as u64;
    }
    file.as_file().sync_all()?;
    commit_unique(file, inbox, &safe_name(name), size, hash.finalize().into(), stopped, deadline, authorized)
}

pub(super) fn safe_name(name: &str) -> String {
    let mut clean: String = name
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(
                    character,
                    '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
                )
            {
                '_'
            } else {
                character
            }
        })
        .collect();
    let start =
        clean.trim_start_matches(|character: char| character.is_whitespace() || character == '.');
    if start.len() != clean.len() {
        clean.drain(..clean.len() - start.len());
    }
    if clean.len() > 220 {
        let ext = clean
            .rfind('.')
            .filter(|&dot| dot > 0 && clean.len() - dot <= 32)
            .map(|dot| clean[dot..].to_owned());
        let suffix = ext.as_deref().unwrap_or("");
        let mut budget = 220usize.saturating_sub(suffix.len());
        let stem_end = clean.len() - suffix.len();
        let mut length = 0;
        for character in clean[..stem_end].chars() {
            if character.len_utf8() > budget {
                break;
            }
            budget -= character.len_utf8();
            length += character.len_utf8();
        }
        let mut truncated = clean[..length].to_owned();
        truncated.push_str(suffix);
        clean = truncated;
    }
    clean.truncate(
        clean
            .trim_end_matches(|character: char| character.is_whitespace() || character == '.')
            .len(),
    );
    if clean.is_empty() {
        "shared-file".into()
    } else {
        clean
    }
}

fn commit_unique(
    mut temporary: NamedTempFile,
    inbox: &Path,
    name: &str,
    size: u64,
    digest: [u8; 32],
    canceled: &AtomicBool,
    deadline: Instant,
    authorized: impl Fn() -> bool,
) -> Result<()> {
    let (stem, ext) = name.rsplit_once('.').map_or((name, ""), |(stem, ext)| {
        (stem, &name[stem.len()..stem.len() + 1 + ext.len()])
    });
    for index in 1..10_000 {
        check_active(canceled, deadline)?;
        let target = if index == 1 {
            inbox.join(name)
        } else {
            inbox.join(format!("{stem} ({index}){ext}"))
        };
        ensure!(authorized(), "file transfer authorization revoked");
        match temporary.persist_noclobber(&target) {
            Ok(_) => return Ok(()),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                temporary = error.file;
            }
            Err(error) => return Err(error.error.into()),
        }
        // After a lost acknowledgement a sender may retry identical bytes.
        // A symlink or another existing file is never opened as our commit target.
        if same_file(&target, size, digest, canceled, deadline).unwrap_or(false) {
            ensure!(authorized(), "file transfer authorization revoked");
            return Ok(());
        }
    }
    bail!("too many files with the same name")
}

fn same_file(
    path: &Path,
    size: u64,
    digest: [u8; 32],
    canceled: &AtomicBool,
    deadline: Instant,
) -> Result<bool> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() != size {
        return Ok(false);
    }
    let mut file = file.take(size + 1);
    let mut hash = Sha256::new();
    let mut buffer = vec![0; BUFFER];
    let mut examined = 0;
    loop {
        check_active(canceled, deadline)?;
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        examined += count as u64;
        hash.update(&buffer[..count]);
    }
    Ok(examined == size && <[u8; 32]>::from(hash.finalize()) == digest)
}

#[test]
fn interrupted_or_revoked_upload_leaves_no_partial_file() {
    let temp = tempfile::tempdir().unwrap();
    let active = AtomicBool::new(false);
    for interrupted in [false, true] {
        let mut input = &b"payload"[..];
        let checks = std::cell::Cell::new(0);
        let result = receive_inbox_upload(&mut input, temp.path(), "file", if interrupted { 8 } else { 7 },
            &active, Instant::now() + Duration::from_secs(5), || {
                checks.set(checks.get() + 1);
                interrupted || checks.get() == 1
            });
        assert!(result.is_err());
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    }
}
