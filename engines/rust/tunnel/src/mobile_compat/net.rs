use std::{
    io::{self, ErrorKind, Read, Write},
    net::{IpAddr, Ipv6Addr, SocketAddr, SocketAddrV6, TcpStream, ToSocketAddrs},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(100);

pub const DEFAULT_COMPANION_PORT: u16 = 48011;

pub(super) struct DeadlineStream {
    sock: TcpStream,
    pub(super) deadline: Option<Instant>,
    cancel: Option<Arc<AtomicBool>>,
}

impl DeadlineStream {
    pub(super) fn new(sock: TcpStream, deadline: Instant) -> Self {
        Self {
            sock,
            deadline: Some(deadline),
            cancel: None,
        }
    }

    pub(super) fn with_cancel(
        sock: TcpStream,
        deadline: Option<Instant>,
        cancel: Option<Arc<AtomicBool>>,
    ) -> Self {
        Self {
            sock,
            deadline,
            cancel,
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    fn abort_if_cancelled(&self) -> io::Result<()> {
        if self.is_cancelled() {
            let _ = self.sock.shutdown(std::net::Shutdown::Both);
            return Err(io::Error::new(
                ErrorKind::ConnectionAborted,
                "authorization_cancelled",
            ));
        }
        Ok(())
    }

    fn apply_write_timeout(&self) -> io::Result<()> {
        self.abort_if_cancelled()?;
        match self.deadline {
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(ErrorKind::TimedOut.into());
                }
                self.sock.set_write_timeout(Some(remaining))
            }
            None => self.sock.set_write_timeout(None),
        }
    }
}

impl Read for DeadlineStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            self.abort_if_cancelled()?;
            let timeout = match self.deadline {
                Some(deadline) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(ErrorKind::TimedOut.into());
                    }
                    if self.cancel.is_some() {
                        Some(remaining.min(CANCEL_POLL_INTERVAL))
                    } else {
                        Some(remaining)
                    }
                }
                None => self.cancel.as_ref().map(|_| CANCEL_POLL_INTERVAL),
            };
            self.sock.set_read_timeout(timeout)?;
            match self.sock.read(buf) {
                Ok(n) => return Ok(n),
                Err(err) if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    self.abort_if_cancelled()?;
                    if self.deadline.is_some_and(|d| Instant::now() >= d) {
                        return Err(ErrorKind::TimedOut.into());
                    }
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => {
                    self.abort_if_cancelled()?;
                }
                Err(err) => return Err(err),
            }
        }
    }
}

impl Write for DeadlineStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.apply_write_timeout()?;
        self.sock.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.apply_write_timeout()?;
        self.sock.flush()
    }
}

fn resolve_ipv6_scope_id(zone: &str) -> Option<u32> {
    if zone.is_empty() || zone.bytes().any(|b| b == 0 || b.is_ascii_control()) {
        return None;
    }
    if let Ok(num) = zone.parse::<u32>() {
        return Some(num);
    }
    #[cfg(unix)]
    {
        let cstr = std::ffi::CString::new(zone).ok()?;
        let idx = unsafe { libc::if_nametoindex(cstr.as_ptr()) };
        if idx != 0 {
            return Some(idx);
        }
    }
    None
}

pub(super) fn parse_literal_socket_addr(host: &str, port: u16) -> Option<SocketAddr> {
    if host.is_empty() || host.trim() != host {
        return None;
    }
    let (bare, bracketed) = if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        if !inner.contains(':') || inner.contains('[') || inner.contains(']') {
            return None;
        }
        (inner, true)
    } else if host.contains('[') || host.contains(']') {
        return None;
    } else {
        (host, false)
    };
    if let Some((ip_part, zone)) = bare.split_once('%') {
        let v6: Ipv6Addr = ip_part.parse().ok()?;
        let scope_id = resolve_ipv6_scope_id(zone)?;
        return Some(SocketAddr::V6(SocketAddrV6::new(v6, port, 0, scope_id)));
    }
    let ip: IpAddr = bare.parse().ok()?;
    if bracketed && !ip.is_ipv6() {
        return None;
    }
    Some(SocketAddr::new(ip, port))
}

#[cfg(target_vendor = "apple")]
fn apple_resolve_ipv4_nat64(ip: std::net::Ipv4Addr, port: u16) -> Vec<SocketAddr> {
    let Ok(c_host) = std::ffi::CString::new(ip.to_string()) else {
        return Vec::new();
    };
    let Ok(c_port) = std::ffi::CString::new(port.to_string()) else {
        return Vec::new();
    };
    let mut hints: libc::addrinfo = unsafe { std::mem::zeroed() };
    hints.ai_family = libc::AF_UNSPEC;
    hints.ai_socktype = libc::SOCK_STREAM;
    hints.ai_flags = libc::AI_ADDRCONFIG;
    let mut res: *mut libc::addrinfo = std::ptr::null_mut();
    let rc = unsafe { libc::getaddrinfo(c_host.as_ptr(), c_port.as_ptr(), &hints, &mut res) };
    if rc != 0 || res.is_null() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cur = res;
    while !cur.is_null() {
        let info = unsafe { &*cur };
        cur = info.ai_next;
        if info.ai_addr.is_null() {
            continue;
        }
        if info.ai_family == libc::AF_INET6
            && (info.ai_addrlen as usize) >= std::mem::size_of::<libc::sockaddr_in6>()
        {
            let sin6 = unsafe { &*(info.ai_addr.cast::<libc::sockaddr_in6>()) };
            let v6 = Ipv6Addr::from(sin6.sin6_addr.s6_addr);
            let sa = SocketAddr::V6(SocketAddrV6::new(v6, port, sin6.sin6_flowinfo, sin6.sin6_scope_id));
            if !out.contains(&sa) {
                out.push(sa);
            }
        } else if info.ai_family == libc::AF_INET
            && (info.ai_addrlen as usize) >= std::mem::size_of::<libc::sockaddr_in>()
        {
            let sin = unsafe { &*(info.ai_addr.cast::<libc::sockaddr_in>()) };
            let v4 = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
            let sa = SocketAddr::new(IpAddr::V4(v4), port);
            if !out.contains(&sa) {
                out.push(sa);
            }
        }
    }
    unsafe { libc::freeaddrinfo(res) };
    out
}

pub(super) fn connect_tcp(host: &str, port: u16, timeout: Duration) -> Result<TcpStream, String> {
    if port == 0 {
        return Err("invalid Host port".into());
    }
    if let Some(addr) = parse_literal_socket_addr(host, port) {
        #[cfg(target_vendor = "apple")]
        if let SocketAddr::V4(v4) = addr {
            if !v4.ip().is_loopback() {
                let synthesized = apple_resolve_ipv4_nat64(*v4.ip(), port);
                if !synthesized.is_empty() {
                    return connect_resolved(&synthesized, timeout);
                }
            }
        }
        return connect_resolved(&[addr], timeout);
    }
    if host.is_empty()
        || host.trim() != host
        || host.contains(':')
        || host.contains('%')
        || host.contains('[')
        || host.contains(']')
    {
        return Err("invalid Host route".into());
    }
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| e.to_string())?
        .collect();
    connect_resolved(&addrs, timeout)
}

fn addr_priority(addr: &SocketAddr) -> (u8, u8) {
    match addr {
        SocketAddr::V4(v4) => {
            let link_local = u8::from(v4.ip().is_link_local());
            (link_local, 0)
        }
        SocketAddr::V6(v6) => {
            let link_local = u8::from(v6.ip().is_unicast_link_local());
            (link_local, 1)
        }
    }
}

pub(super) fn connect_resolved(addrs: &[SocketAddr], timeout: Duration) -> Result<TcpStream, String> {
    let mut ordered = addrs.to_vec();
    ordered.sort_by_key(addr_priority);
    let started = Instant::now();
    let mut error = "cannot resolve host".to_owned();
    for (index, addr) in ordered.iter().enumerate() {
        let remaining = timeout.saturating_sub(started.elapsed());
        let share = remaining / (ordered.len() - index) as u32;
        if share.is_zero() {
            return Err("Host connection timed out".into());
        }
        match TcpStream::connect_timeout(addr, share) {
            Ok(socket) => return Ok(socket),
            Err(err) => error = err.to_string(),
        }
    }
    Err(error)
}
