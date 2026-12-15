use anyhow::{bail, ensure, Result};
use piulink_file_transfer::MAX_DIRECTORY_BYTES;
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAGIC: &[u8; 8] = b"PIULINK1";
const DIRECTORY_MAGIC: &[u8; 8] = b"PIUDIR01";
pub(super) const MAX_BYTES: u64 = 2_147_483_648;
pub(super) const BUFFER: usize = 65_536;
pub(super) const CONNECT: Duration = Duration::from_secs(4);
pub(super) const HANDSHAKE: Duration = Duration::from_secs(10);
pub(super) const IDLE: Duration = Duration::from_secs(120);
pub(super) const ACK: Duration = Duration::from_secs(180);
pub(super) const DIRECTORY_ACK: Duration = Duration::from_secs(15 * 60);
pub(super) const TOTAL: Duration = Duration::from_secs(3600);
pub(super) const POLL: Duration = Duration::from_millis(200);

pub(super) struct TransferSocket<'a> {
    stream: TcpStream,
    canceled: &'a AtomicBool,
    route_closed: Option<&'a AtomicBool>,
    total: Instant,
    operation: Instant,
}

impl<'a> TransferSocket<'a> {
    pub(super) fn new(
        stream: TcpStream,
        canceled: &'a AtomicBool,
        route_closed: Option<&'a AtomicBool>,
        total: Instant,
    ) -> Result<Self> {
        stream.set_nonblocking(false)?;
        stream.set_nodelay(true)?;
        let _ = socket2::SockRef::from(&stream).set_keepalive(true);
        Ok(Self {
            stream,
            canceled,
            route_closed,
            total,
            operation: Instant::now() + HANDSHAKE,
        })
    }

    pub(super) fn deadline(&mut self, duration: Duration) {
        self.operation = Instant::now() + duration;
    }

    fn timeout(&self) -> io::Result<Duration> {
        check_active(self.canceled, self.total.min(self.operation))?;
        if self
            .route_closed
            .is_some_and(|closed| closed.load(Ordering::Acquire))
        {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "file tunnel closed",
            ));
        }
        Ok(self
            .total
            .min(self.operation)
            .saturating_duration_since(Instant::now())
            .min(POLL)
            .max(Duration::from_millis(1)))
    }

    fn retry(error: &io::Error) -> bool {
        matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
        )
    }
}

impl Read for TransferSocket<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        loop {
            self.stream.set_read_timeout(Some(self.timeout()?))?;
            match self.stream.read(bytes) {
                Err(error) if Self::retry(&error) => (),
                result => return result,
            }
        }
    }
}

impl Write for TransferSocket<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            self.stream.set_write_timeout(Some(self.timeout()?))?;
            match self.stream.write(bytes) {
                Err(error) if Self::retry(&error) => (),
                result => return result,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

pub(super) fn check_active(canceled: &AtomicBool, deadline: Instant) -> io::Result<()> {
    if canceled.load(Ordering::Acquire) {
        return Err(io::Error::other("file transfer canceled"));
    }
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "file transfer timed out",
        ));
    }
    Ok(())
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(super) enum PayloadKind {
    File,
    Directory,
}

impl PayloadKind {
    fn magic(self) -> &'static [u8; 8] {
        match self {
            Self::File => MAGIC,
            Self::Directory => DIRECTORY_MAGIC,
        }
    }

    fn valid_length(self, size: u64) -> bool {
        match self {
            Self::File => size <= MAX_BYTES,
            Self::Directory => (9..=MAX_DIRECTORY_BYTES).contains(&size),
        }
    }
}

#[derive(Debug, Copy, Clone)]
pub(super) struct Header {
    pub(super) kind: PayloadKind,
    pub(super) device: usize,
    pub(super) token: usize,
    pub(super) name: usize,
    pub(super) size: u64,
}

impl Header {
    pub(super) fn from_lengths(
        kind: PayloadKind,
        device: usize,
        token: usize,
        name: usize,
        size: u64,
    ) -> Result<Self> {
        ensure!(
            (8..=128).contains(&device)
                && (32..=128).contains(&token)
                && (1..=512).contains(&name)
                && kind.valid_length(size),
            "invalid file transfer header"
        );
        Ok(Self {
            kind,
            device,
            token,
            name,
            size,
        })
    }

    pub(super) fn read(reader: &mut impl Read) -> Result<Self> {
        let mut wire = [0; 22];
        reader.read_exact(&mut wire)?;
        let kind = match &wire[..8] {
            magic if magic == MAGIC => PayloadKind::File,
            magic if magic == DIRECTORY_MAGIC => PayloadKind::Directory,
            _ => bail!("invalid file transfer protocol"),
        };
        let length =
            |offset: usize| usize::from(u16::from_be_bytes([wire[offset], wire[offset + 1]]));
        Self::from_lengths(
            kind,
            length(8),
            length(10),
            length(12),
            u64::from_be_bytes(wire[14..].try_into()?),
        )
    }

    pub(super) fn encode(self) -> [u8; 22] {
        let mut wire = [0; 22];
        wire[..8].copy_from_slice(self.kind.magic());
        wire[8..10].copy_from_slice(&(self.device as u16).to_be_bytes());
        wire[10..12].copy_from_slice(&(self.token as u16).to_be_bytes());
        wire[12..14].copy_from_slice(&(self.name as u16).to_be_bytes());
        wire[14..22].copy_from_slice(&self.size.to_be_bytes());
        wire
    }
}
