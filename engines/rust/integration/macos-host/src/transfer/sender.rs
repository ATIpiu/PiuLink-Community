use super::{
    protocol::{
        check_active, Header, PayloadKind, TransferSocket, ACK, BUFFER, CONNECT, DIRECTORY_ACK,
        IDLE, POLL, TOTAL,
    },
    tls::{peer_certificate, TransferIdentity},
};
use crate::{enrollment_transport::local_route, listener::HostAddress};
use anyhow::{anyhow, ensure, Context, Result};
use piulink_file_transfer::{pack_directory, validate_directory_name};
use rustls::{pki_types::ServerName, ClientConfig, ClientConnection, StreamOwned};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::{atomic::AtomicBool, Arc},
    time::Instant,
};
use tempfile::Builder as TempBuilder;

pub(crate) struct SendEndpoint {
    address: SocketAddr,
    route_closed: Option<Arc<AtomicBool>>,
}

impl SendEndpoint {
    pub(crate) fn lan(address: SocketAddr) -> Self {
        Self {
            address,
            route_closed: None,
        }
    }

    pub(crate) fn tunnel(port: u16, route_closed: Arc<AtomicBool>) -> Self {
        Self {
            address: SocketAddr::from(([127, 0, 0, 1], port)),
            route_closed: Some(route_closed),
        }
    }
}

pub(crate) struct SendTarget<'a> {
    pub endpoints: &'a [SendEndpoint],
    pub fingerprint: [u8; 32],
    pub device_id: &'a str,
    pub token: &'a str,
}

pub(crate) fn send_file(
    path: &Path,
    target: SendTarget<'_>,
    identity: &TransferIdentity,
    is_still_paired: impl Fn(&[u8]) -> bool,
    canceled: &AtomicBool,
    progress: impl FnMut(u64, u64),
) -> Result<()> {
    let total = Instant::now() + TOTAL;
    check_active(canceled, total)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .context("cannot open selected file")?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "select a regular file");
    let name = path
        .file_name()
        .and_then(|part| part.to_str())
        .context("invalid file name")?;
    send_payload(
        file,
        name,
        PayloadKind::File,
        target,
        identity,
        is_still_paired,
        canceled,
        total,
        progress,
    )
}

#[derive(Debug)]
pub(crate) struct FolderPreparationFailed;

impl std::fmt::Display for FolderPreparationFailed {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output.write_str("cannot prepare selected folder")
    }
}

impl std::error::Error for FolderPreparationFailed {}

pub(crate) fn send_directory(
    path: &Path,
    target: SendTarget<'_>,
    identity: &TransferIdentity,
    is_still_paired: impl Fn(&[u8]) -> bool,
    canceled: &AtomicBool,
    progress: impl FnMut(u64, u64),
) -> Result<()> {
    let total = Instant::now() + TOTAL;
    check_active(canceled, total)?;
    let name = path
        .file_name()
        .and_then(|part| part.to_str())
        .context(FolderPreparationFailed)?;
    validate_directory_name(name).context(FolderPreparationFailed)?;
    let scratch = TempBuilder::new()
        .prefix("piulink-folder-")
        .tempdir()
        .context(FolderPreparationFailed)?;
    let archive = scratch.path().join("directory.bin");
    pack_directory(path, &archive, || check_active(canceled, total).is_ok())
        .context(FolderPreparationFailed)?;
    let file = File::open(archive).context(FolderPreparationFailed)?;
    send_payload(
        file,
        name,
        PayloadKind::Directory,
        target,
        identity,
        is_still_paired,
        canceled,
        total,
        progress,
    )
}

#[allow(clippy::too_many_arguments)]
fn send_payload(
    mut file: File,
    name: &str,
    kind: PayloadKind,
    target: SendTarget<'_>,
    identity: &TransferIdentity,
    is_still_paired: impl Fn(&[u8]) -> bool,
    canceled: &AtomicBool,
    total: Instant,
    mut progress: impl FnMut(u64, u64),
) -> Result<()> {
    let header = Header::from_lengths(
        kind,
        target.device_id.len(),
        target.token.len(),
        name.len(),
        file.metadata()?.len(),
    )?;
    let config = identity.client_config(target.fingerprint)?;
    let mut authenticated = None;
    let mut last_error = None;
    for endpoint in target.endpoints {
        check_active(canceled, total)?;
        match connect_peer(endpoint, config.clone(), canceled, total).and_then(|stream| {
            let certificate = peer_certificate(stream.conn.peer_certificates())?;
            ensure!(
                is_still_paired(certificate),
                "file transfer device is no longer paired"
            );
            Ok(stream)
        }) {
            Ok(stream) => {
                authenticated = Some(stream);
                break;
            }
            Err(error) => last_error = Some(error),
        }
    }
    check_active(canceled, total)?;
    let mut stream = authenticated
        .ok_or_else(|| {
            last_error.unwrap_or_else(|| anyhow!("paired device has no eligible address"))
        })
        .context("could not connect to the paired file transfer receiver")?;
    let certificate = peer_certificate(stream.conn.peer_certificates())?.to_vec();
    stream.sock.deadline(IDLE);
    stream.write_all(&header.encode())?;
    stream.write_all(target.device_id.as_bytes())?;
    stream.write_all(target.token.as_bytes())?;
    stream.write_all(name.as_bytes())?;

    let mut buffer = vec![0; BUFFER];
    let mut sent = 0;
    let mut notified = Instant::now();
    progress(0, header.size);
    while sent < header.size {
        check_active(canceled, total)?;
        let length = (header.size - sent).min(BUFFER as u64) as usize;
        let count = file.read(&mut buffer[..length])?;
        ensure!(count != 0, "selected file was truncated during transfer");
        stream.sock.deadline(IDLE);
        stream.write_all(&buffer[..count])?;
        sent += count as u64;
        if sent == header.size || notified.elapsed() >= POLL {
            ensure!(
                is_still_paired(&certificate),
                "file transfer device is no longer paired"
            );
            progress(sent, header.size);
            notified = Instant::now();
        }
    }
    stream.flush()?;
    stream.sock.deadline(if kind == PayloadKind::Directory {
        DIRECTORY_ACK
    } else {
        ACK
    });
    let mut ack = [0];
    stream
        .read_exact(&mut ack)
        .context("no save confirmation received from the paired device")?;
    ensure!(ack == [1], "the paired device could not save the file");
    Ok(())
}

pub(super) fn connect_peer<'a>(
    endpoint: &'a SendEndpoint,
    config: Arc<ClientConfig>,
    canceled: &'a AtomicBool,
    total: Instant,
) -> Result<StreamOwned<ClientConnection, TransferSocket<'a>>> {
    let address = endpoint.address;
    let route_closed = endpoint.route_closed.as_deref();
    if let Some(closed) = route_closed {
        check_active(closed, total)?;
    }
    let socket = TcpStream::connect_timeout(&address, CONNECT)?;
    let local = HostAddress::from(socket.local_addr()?);
    let eligible = if route_closed.is_some() {
        local.ip().is_loopback() && address.ip().is_loopback()
    } else {
        local_route(local, HostAddress::from(address))
    };
    ensure!(eligible, "file transfer requires an authorized route");
    let mut socket = TransferSocket::new(socket, canceled, route_closed, total)?;
    let mut connection = ClientConnection::new(config, ServerName::IpAddress(address.ip().into()))?;
    while connection.is_handshaking() {
        connection.complete_io(&mut socket)?;
    }
    Ok(StreamOwned::new(connection, socket))
}
