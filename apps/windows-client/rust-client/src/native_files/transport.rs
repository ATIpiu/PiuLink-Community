use super::directory::{is_directory_header, Kind, TemporaryArchive};
use super::protocol::{read_header, DropTransferAckV2};
use super::{
    DESKTOP_PORT, DIRECTORY_COMMIT_TIMEOUT, MAX_RECEIVERS, POLL_INTERVAL, STANDARD_PORT,
    TRANSFER_IDLE,
};
use piulink_file_transfer::{unpack_directory, Inbox, MAXIMUM_CHUNK};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    cell::Cell,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

pub(super) const CANCELLED_MESSAGE: &str = "文件传输已取消。";
pub(super) const ACK_CANCELLED_MESSAGE: &str =
    "文件数据已发送，但在等待远端确认时已取消；保存结果未知，请检查远端下载目录。";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SendItemError {
    CancelledBeforeComplete,
    CancelledAwaitingAck,
    Other(String),
}

impl SendItemError {
    pub(super) fn into_message(self) -> String {
        match self {
            Self::CancelledBeforeComplete => CANCELLED_MESSAGE.into(),
            Self::CancelledAwaitingAck => ACK_CANCELLED_MESSAGE.into(),
            Self::Other(message) => message,
        }
    }
}

pub(super) fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err(CANCELLED_MESSAGE.into())
    } else {
        Ok(())
    }
}

pub(super) fn open_selected_file(path: &Path) -> io::Result<(File, u64)> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1); // FILE_SHARE_READ
    }
    let input = options.open(path)?;
    let metadata = input.metadata()?;
    if !metadata.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok((input, metadata.len()))
}

pub(super) fn send_file(
    output: impl Read + Write,
    input: &mut impl Read,
    header: &[u8],
    size: u64,
    timing: &TransferTiming<'_>,
    progress: impl FnMut(u64, bool),
) -> Result<(), String> {
    send_file_detailed(output, input, header, size, timing, progress)
        .map_err(SendItemError::into_message)
}

pub(super) fn send_file_detailed(
    mut output: impl Read + Write,
    input: &mut impl Read,
    header: &[u8],
    size: u64,
    timing: &TransferTiming<'_>,
    mut progress: impl FnMut(u64, bool),
) -> Result<(), SendItemError> {
    let transfer = (|| -> io::Result<()> {
        timing.check_alive()?;
        output.write_all(header)?;
        progress(0, false);
        let mut block = [0; MAXIMUM_CHUNK];
        let mut sent = 0;
        let mut last_report = Instant::now();
        while sent < size {
            timing.set_idle(TRANSFER_IDLE);
            timing.check_alive()?;
            let length = (size - sent).min(block.len() as u64) as usize;
            let received = input.read(&mut block[..length])?;
            if received == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            output.write_all(&block[..received])?;
            sent += received as u64;
            if sent == size || last_report.elapsed() >= Duration::from_millis(200) {
                progress(sent, false);
                last_report = Instant::now();
            }
        }
        timing.set_idle(TRANSFER_IDLE);
        output.flush()
    })();
    transfer.map_err(|error| match error.kind() {
        _ if timing.stopped.load(Ordering::Acquire) => SendItemError::CancelledBeforeComplete,
        io::ErrorKind::TimedOut => {
            SendItemError::Other("传输连续两分钟没有进展，连接已中止。".into())
        }
        _ => SendItemError::Other(format!("文件传输中断（{error}）。")),
    })?;

    let mut ack = [0];
    timing.set_idle(if is_directory_header(header) {
        DIRECTORY_COMMIT_TIMEOUT
    } else {
        Duration::from_secs(180)
    });
    if output.read_exact(&mut ack).is_err() {
        if timing.stopped.load(Ordering::Acquire) {
            return Err(SendItemError::CancelledAwaitingAck);
        }
        return Err(SendItemError::Other(
            "主机未确认保存，请检查主机的下载文件夹后再决定是否重试。".into(),
        ));
    }
    if ack[0] != 1 {
        return Err(SendItemError::Other("主机拒绝或未能保存该文件。".into()));
    }
    progress(size, true);
    Ok(())
}

pub(super) fn send_file_detailed_v2(
    mut output: impl Read + Write,
    input: &mut impl Read,
    header: &[u8],
    size: u64,
    timing: &TransferTiming<'_>,
    mut progress: impl FnMut(u64, bool),
) -> Result<DropTransferAckV2, SendItemError> {
    let transfer = (|| -> io::Result<()> {
        timing.check_alive()?;
        output.write_all(header)?;
        progress(0, false);
        let mut block = [0; MAXIMUM_CHUNK];
        let mut sent = 0;
        let mut last_report = Instant::now();
        while sent < size {
            timing.set_idle(TRANSFER_IDLE);
            timing.check_alive()?;
            let length = (size - sent).min(block.len() as u64) as usize;
            let received = input.read(&mut block[..length])?;
            if received == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            output.write_all(&block[..received])?;
            sent += received as u64;
            if sent == size || last_report.elapsed() >= Duration::from_millis(200) {
                progress(sent, false);
                last_report = Instant::now();
            }
        }
        timing.set_idle(TRANSFER_IDLE);
        output.flush()
    })();
    transfer.map_err(|error| match error.kind() {
        _ if timing.stopped.load(Ordering::Acquire) => SendItemError::CancelledBeforeComplete,
        io::ErrorKind::TimedOut => {
            SendItemError::Other("传输连续两分钟没有进展，连接已中止。".into())
        }
        _ => SendItemError::Other(format!("文件传输中断（{error}）。")),
    })?;

    let mut ack = [0u8; 1];
    timing.set_idle(
        if header.starts_with(piulink_file_transfer::MAGIC_V2_DIR) {
            DIRECTORY_COMMIT_TIMEOUT
        } else {
            Duration::from_secs(180)
        },
    );
    if output.read_exact(&mut ack).is_err() {
        if timing.stopped.load(Ordering::Acquire) {
            return Err(SendItemError::CancelledAwaitingAck);
        }
        return Err(SendItemError::Other(
            "主机未确认保存，请检查主机的下载文件夹后再决定是否重试。".into(),
        ));
    }
    if ack[0] != 1 {
        return Err(SendItemError::Other("主机拒绝或未能保存该文件。".into()));
    }
    let mut meta_len_buf = [0u8; 2];
    let meta = if output.read_exact(&mut meta_len_buf).is_ok() {
        let meta_len = u16::from_be_bytes(meta_len_buf) as usize;
        if meta_len > 0 && meta_len <= 16 * 1024 {
            let mut meta_buf = vec![0u8; meta_len];
            if output.read_exact(&mut meta_buf).is_ok() {
                serde_json::from_slice::<DropTransferAckV2>(&meta_buf).unwrap_or_default()
            } else {
                DropTransferAckV2::default()
            }
        } else {
            DropTransferAckV2::default()
        }
    } else {
        DropTransferAckV2::default()
    };
    progress(size, true);
    Ok(meta)
}

pub(super) fn receive_file(
    mut input: impl Read + Write,
    inbox: &Path,
    device: &str,
    authenticate: impl FnOnce(&[u8]) -> io::Result<()>,
    timing: &TransferTiming<'_>,
    saved: impl FnOnce(PathBuf),
) -> io::Result<()> {
    let received = (|| {
        timing.check_alive()?;
        let (name, size, kind) = read_header(&mut input, device, authenticate)?;
        timing.check_alive()?;
        match kind {
            Kind::File => {
                let mut file = Inbox::new(inbox.to_path_buf(), &name, size)?;
                read_payload(&mut input, size, timing, |data| file.write(data))?;
                timing.set_idle(TRANSFER_IDLE);
                timing.check_alive()?;
                file.commit(|| timing.check_alive().is_ok())
                    .map(|name| inbox.join(name))
            }
            Kind::Directory => {
                let archive = TemporaryArchive::create(inbox)?;
                {
                    let mut file = OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&archive.path)?;
                    read_payload(&mut input, size, timing, |data| file.write_all(data))?;
                    file.flush()?;
                }
                timing.set_idle(DIRECTORY_COMMIT_TIMEOUT);
                timing.check_alive()?;
                unpack_directory(&archive.path, inbox, &name, || timing.check_alive().is_ok())
            }
        }
    })();
    match received {
        Ok(path) => {
            timing.set_idle(Duration::from_secs(5));
            let ack = input.write_all(&[1]).and_then(|()| input.flush());
            saved(path);
            ack
        }
        Err(error) => {
            if !timing.stopped.load(Ordering::Acquire) {
                timing.set_idle(Duration::from_secs(2));
                let _ = input.write_all(&[0]).and_then(|()| input.flush());
            }
            Err(error)
        }
    }
}

fn read_payload(
    input: &mut impl Read,
    mut remaining: u64,
    timing: &TransferTiming<'_>,
    mut write: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut block = [0; MAXIMUM_CHUNK];
    while remaining > 0 {
        timing.set_idle(TRANSFER_IDLE);
        timing.check_alive()?;
        let length = remaining.min(block.len() as u64) as usize;
        let count = input.read(&mut block[..length])?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        write(&block[..count])?;
        remaining -= count as u64;
    }
    Ok(())
}

pub(super) fn accept_tls<'timing, 'stop>(
    socket: TcpStream,
    config: Arc<ServerConfig>,
    timing: &'timing TransferTiming<'stop>,
) -> io::Result<StreamOwned<ServerConnection, TransferIo<'timing, 'stop, TcpStream>>> {
    configure_socket(&socket)?;
    let mut tls = StreamOwned::new(
        ServerConnection::new(config).map_err(io::Error::other)?,
        timing.wrap(socket),
    );
    while tls.conn.is_handshaking() {
        tls.conn.complete_io(&mut tls.sock)?;
    }
    Ok(tls)
}

pub(super) fn configure_socket(socket: &TcpStream) -> io::Result<()> {
    socket.set_nonblocking(false)?;
    socket.set_nodelay(true)?;
    socket.set_read_timeout(Some(POLL_INTERVAL))?;
    socket.set_write_timeout(Some(POLL_INTERVAL))
}

pub(super) fn listen_receiver(tunnel: bool) -> io::Result<TcpListener> {
    if tunnel {
        return listen(Ipv4Addr::LOCALHOST.into(), DESKTOP_PORT);
    }
    match listen(Ipv6Addr::UNSPECIFIED.into(), STANDARD_PORT) {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
            ) =>
        {
            listen(Ipv6Addr::UNSPECIFIED.into(), DESKTOP_PORT)
        }
        result => result,
    }
}

pub(super) fn listen(address: IpAddr, port: u16) -> io::Result<TcpListener> {
    let endpoint = SocketAddr::new(address, port);
    let socket = Socket::new(
        Domain::for_address(endpoint),
        Type::STREAM,
        Some(Protocol::TCP),
    )?;
    if address.is_ipv6() {
        socket.set_only_v6(false)?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{
            setsockopt, WSAGetLastError, SOCKET_ERROR, SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
        };
        let exclusive = 1_i32.to_ne_bytes();
        let result = unsafe {
            setsockopt(
                socket.as_raw_socket() as usize,
                SOL_SOCKET,
                SO_EXCLUSIVEADDRUSE,
                exclusive.as_ptr(),
                exclusive.len() as i32,
            )
        };
        if result == SOCKET_ERROR {
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }
    }
    socket.bind(&endpoint.into())?;
    socket.listen(MAX_RECEIVERS as i32)?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

pub(super) fn is_poll_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

pub(super) struct TransferTiming<'a> {
    pub(super) stopped: &'a AtomicBool,
    deadline: Cell<Instant>,
    end: Option<Instant>,
}

impl<'a> TransferTiming<'a> {
    pub(super) fn new(stopped: &'a AtomicBool, idle: Duration, limit: Option<Duration>) -> Self {
        let now = Instant::now();
        Self {
            stopped,
            deadline: Cell::new(now + idle),
            end: limit.map(|duration| now + duration),
        }
    }

    pub(super) fn wrap<S>(&self, stream: S) -> TransferIo<'_, 'a, S> {
        TransferIo {
            stream,
            timing: self,
        }
    }

    pub(super) fn set_idle(&self, idle: Duration) {
        let deadline = Instant::now() + idle;
        self.deadline
            .set(deadline.min(self.end.unwrap_or(deadline)));
    }

    pub(super) fn check_alive(&self) -> io::Result<()> {
        if self.stopped.load(Ordering::Acquire) {
            // read_exact and write_all retry Interrupted automatically.
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        if Instant::now() >= self.deadline.get() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}

pub(super) struct TransferIo<'timing, 'stop, S> {
    stream: S,
    timing: &'timing TransferTiming<'stop>,
}

impl<S> TransferIo<'_, '_, S> {
    fn poll<T>(&mut self, mut operation: impl FnMut(&mut S) -> io::Result<T>) -> io::Result<T> {
        loop {
            self.timing.check_alive()?;
            match operation(&mut self.stream) {
                Err(error) if is_poll_timeout(&error) => continue,
                result => return result,
            }
        }
    }
}

impl<S: Read> Read for TransferIo<'_, '_, S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.poll(|stream| stream.read(buffer))
    }
}

impl<S: Write> Write for TransferIo<'_, '_, S> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.poll(|stream| stream.write(buffer))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.poll(Write::flush)
    }
}
