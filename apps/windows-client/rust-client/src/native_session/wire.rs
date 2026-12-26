use piulink_client_core::{ipv6_address, Endpoint as CoreEndpoint};
#[cfg(test)]
use piulink_client_core::GAMESTREAM_PORT;
use rustls::pki_types::ServerName;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream, ToSocketAddrs},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const HEADER_LIMIT: usize = 32 * 1024;

#[derive(Clone)]
pub(super) struct Endpoint {
    pub host: String,
    pub port: u16,
}

impl Endpoint {
    pub fn parse(input: &str) -> Result<Self, String> {
        let parsed = CoreEndpoint::parse(input)?;
        Ok(Self {
            host: parsed.host,
            port: parsed.port,
        })
    }

    pub fn authority(&self, port: u16) -> String {
        CoreEndpoint {
            host: self.host.clone(),
            port: self.port,
        }
        .authority(port)
    }

    pub fn server_name(&self) -> Result<ServerName<'static>, String> {
        CoreEndpoint {
            host: self.host.clone(),
            port: self.port,
        }
        .server_name()
    }

    pub fn connect(&self, deadline: Instant) -> Result<DeadlineSocket<'static>, String> {
        if let Some(addr) = ipv6_address(&self.host, self.port) {
            return DeadlineSocket::connect(addr, deadline);
        }
        let addresses: Vec<SocketAddr> = (self.host.as_str(), self.port)
            .to_socket_addrs()
            .map_err(dns_or_io_error)?
            .collect();
        let mut last_error = "找不到此主机的网络地址。".to_owned();
        let total = addresses.len();
        for (index, address) in addresses.into_iter().enumerate() {
            let connect_deadline = attempt_deadline(Instant::now(), deadline, total - index);
            match DeadlineSocket::connect_with_timeout(address, connect_deadline, deadline) {
                Ok(stream) => return Ok(stream),
                Err(error) => last_error = error,
            }
        }
        Err(last_error)
    }
}

fn attempt_deadline(now: Instant, overall_deadline: Instant, remaining_attempts: usize) -> Instant {
    let remaining_budget = overall_deadline.saturating_duration_since(now);
    if remaining_attempts <= 1 {
        return overall_deadline;
    }
    let per_attempt = (remaining_budget / remaining_attempts as u32)
        .max(Duration::from_millis(250))
        .min(Duration::from_secs(2))
        .min(remaining_budget);
    now + per_attempt
}

pub(crate) struct DeadlineSocket<'a> {
    socket: TcpStream,
    deadline: Instant,
    cancel: Option<&'a AtomicBool>,
}

impl<'a> DeadlineSocket<'a> {
    pub fn connect(addr: SocketAddr, deadline: Instant) -> Result<Self, String> {
        Self::connect_with_timeout(addr, deadline, deadline)
    }

    fn connect_with_timeout(
        addr: SocketAddr,
        connect_deadline: Instant,
        io_deadline: Instant,
    ) -> Result<Self, String> {
        let socket =
            TcpStream::connect_timeout(&addr, remaining(connect_deadline).map_err(io_error)?)
                .map_err(io_error)?;
        Ok(Self {
            socket,
            deadline: io_deadline,
            cancel: None,
        })
    }

    pub fn connect_retry_refused(
        addr: SocketAddr,
        deadline: Instant,
        cancel: Option<&AtomicBool>,
    ) -> Result<Self, String> {
        for delay_ms in [150u64, 300] {
            if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                return Err("串流操作已取消。".into());
            }
            match TcpStream::connect_timeout(&addr, remaining(deadline).map_err(io_error)?) {
                Ok(socket) => {
                    return Ok(Self {
                        socket,
                        deadline,
                        cancel: None,
                    });
                }
                Err(err) if err.kind() == io::ErrorKind::ConnectionRefused => {
                    let wait = Duration::from_millis(delay_ms);
                    if Instant::now() + wait >= deadline {
                        return Err(io_error(err));
                    }
                    std::thread::sleep(wait);
                }
                Err(err) => return Err(io_error(err)),
            }
        }
        Self::connect(addr, deadline)
    }

    pub(crate) fn with_cancel<'b>(self, cancel: Option<&'b AtomicBool>) -> DeadlineSocket<'b> {
        DeadlineSocket {
            socket: self.socket,
            deadline: self.deadline,
            cancel,
        }
    }

    pub fn peer_addr(&self) -> Result<SocketAddr, String> {
        self.socket.peer_addr().map_err(io_error)
    }

    pub(crate) fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    pub fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }

    pub fn into_inner(self) -> TcpStream {
        self.socket
    }

    fn io<T>(
        &mut self,
        mut op: impl FnMut(&mut TcpStream, Duration) -> io::Result<T>,
    ) -> io::Result<T> {
        let Some(cancel) = self.cancel else {
            return op(&mut self.socket, remaining(self.deadline)?);
        };
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            let timeout = remaining(self.deadline)?.min(Duration::from_millis(125));
            match op(&mut self.socket, timeout) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) => {}
                result => return result,
            }
        }
    }
}

impl Read for DeadlineSocket<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.io(|socket, timeout| {
            socket.set_read_timeout(Some(timeout))?;
            socket.read(buffer)
        })
    }
}

impl Write for DeadlineSocket<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.io(|socket, timeout| {
            socket.set_write_timeout(Some(timeout))?;
            socket.write(buffer)
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}

fn remaining(deadline: Instant) -> io::Result<std::time::Duration> {
    let timeout = deadline.saturating_duration_since(Instant::now());
    if timeout.is_zero() {
        Err(io::ErrorKind::TimedOut.into())
    } else {
        Ok(timeout)
    }
}

fn dns_or_io_error(error: io::Error) -> String {
    match error.raw_os_error() {
        Some(11001 | 11002 | 11003 | 11004) => {
            return "无法解析主机地址，请检查 IP 或域名是否正确。".into();
        }
        _ => {}
    }
    let msg = error.to_string().to_ascii_lowercase();
    if msg.contains("no such host")
        || msg.contains("failed to lookup address")
        || msg.contains("name or service not known")
        || msg.contains("temporary failure in name resolution")
        || msg.contains("getaddrinfo")
        || matches!(error.kind(), io::ErrorKind::Other)
        || format!("{}", error.kind()).contains("uncategorized")
    {
        return "无法解析主机地址，请检查 IP 或域名是否正确。".into();
    }
    io_error(error)
}

pub(super) fn io_error(error: io::Error) -> String {
    if matches!(error.raw_os_error(), Some(11001 | 11002 | 11003 | 11004)) {
        return "无法解析主机地址，请检查 IP 或域名是否正确。".into();
    }
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => "等待 Host 响应超时。".into(),
        io::ErrorKind::ConnectionRefused => "Host 拒绝了连接，请确认对方已开启 PiuLink。".into(),
        io::ErrorKind::ConnectionReset => "Host 重置了连接，请稍后重试。".into(),
        io::ErrorKind::ConnectionAborted => "连接已中断。".into(),
        io::ErrorKind::AddrNotAvailable => "目标网络地址不可用，请检查 IP 或端口是否正确。".into(),
        io::ErrorKind::PermissionDenied => "连接被系统或防火墙拦截，请检查防火墙放行规则。".into(),
        io::ErrorKind::UnexpectedEof => "Host 提前关闭了连接。".into(),
        io::ErrorKind::InvalidData => {
            let detail = error
                .get_ref()
                .and_then(|inner| inner.downcast_ref::<rustls::Error>())
                .map(|tls| format!("{tls:?}"))
                .unwrap_or_else(|| error.to_string());
            crate::settings::record_event_detail("connect.tls", format!("invalid data: {detail}"));
            let lower = detail.to_ascii_lowercase();
            if lower.contains("certificate") || lower.contains("invalidcertificate") {
                "Host TLS 证书校验失败，请重新配对或确认目标设备无误。".into()
            } else if lower.contains("alertreceived") || lower.contains("handshake") {
                "Host 拒绝了 TLS 握手或客户端认证，请检查配对状态后重试。".into()
            } else if lower.contains("corruptmessage")
                || lower.contains("inappropriate")
                || lower.contains("invalidmessage")
            {
                "目标端口返回的不是有效的 TLS 数据，请确认连接地址与端口正确。".into()
            } else {
                format!("无法连接 Host（TLS 握手或数据无效：{detail}）。")
            }
        }
        kind => {
            let kind_str = kind.to_string();
            let raw_msg = error.to_string().to_ascii_lowercase();
            if raw_msg.contains("no such host")
                || raw_msg.contains("failed to lookup")
                || raw_msg.contains("getaddrinfo")
                || kind_str.contains("uncategorized")
            {
                "无法解析主机地址，请检查 IP 或域名是否正确。".into()
            } else if raw_msg.contains("unreachable") {
                "无法到达目标主机，请检查双方是否在同一网络或已开启公网直连。".into()
            } else {
                "无法连接 Host，请检查目标地址、端口及网络状态。".into()
            }
        }
    }
}

pub(crate) struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

pub(super) fn request(
    stream: &mut (impl Read + Write),
    host: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    max_body: usize,
) -> Result<HttpResponse, String> {
    request_staged(stream, host, method, path, headers, body, max_body, None)
}

pub(super) fn request_staged(
    stream: &mut (impl Read + Write),
    host: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    max_body: usize,
    mut stage: Option<&mut &'static str>,
) -> Result<HttpResponse, String> {
    if !matches!(method, "GET" | "POST" | "PUT" | "DELETE")
        || !path.starts_with('/')
        || path.starts_with("//")
        || !path.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err("Host 请求参数无效。".into());
    }

    let mut request = Zeroizing::new(format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n"
    ));
    for &(name, value) in headers {
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            || ["Content-Length", "Connection", "Host", "Transfer-Encoding"]
                .iter()
                .any(|reserved| name.eq_ignore_ascii_case(reserved))
            || !value
                .bytes()
                .all(|byte| byte == b' ' || byte.is_ascii_graphic())
        {
            return Err("Host 请求头无效。".into());
        }
        request.push_str(name);
        request.push_str(": ");
        request.push_str(value);
        request.push_str("\r\n");
    }
    if !body.is_empty() || matches!(method, "POST" | "PUT") {
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    if let Some(s) = stage.as_deref_mut() {
        *s = "http_write";
    }
    stream.write_all(request.as_bytes()).map_err(io_error)?;
    stream.write_all(body).map_err(io_error)?;
    stream.flush().map_err(io_error)?;
    response_staged(&mut BufReader::new(stream), max_body, stage)
}

#[cfg(test)]
fn response(reader: &mut impl BufRead, max_body: usize) -> Result<HttpResponse, String> {
    response_staged(reader, max_body, None)
}

fn response_staged(
    reader: &mut impl BufRead,
    max_body: usize,
    mut stage: Option<&mut &'static str>,
) -> Result<HttpResponse, String> {
    if let Some(s) = stage.as_deref_mut() {
        *s = "http_headers";
    }
    let mut header_bytes = Vec::new();
    loop {
        let start = header_bytes.len();
        if read_line(reader, &mut header_bytes, HEADER_LIMIT - start)? == 2 {
            break;
        }
    }
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut response = httparse::Response::new(&mut headers);
    if !matches!(
        response.parse(&header_bytes),
        Ok(httparse::Status::Complete(_))
    ) {
        return Err("Host 返回了无效的 HTTP 响应。".into());
    }
    let status = response.code.ok_or("Host 未返回 HTTP 状态。")?;
    let mut length = None;
    let mut chunked = false;
    for header in response.headers {
        if header.name.eq_ignore_ascii_case("Content-Length") {
            if length.is_some() {
                return Err("Host 返回了重复的 HTTP 长度。".into());
            }
            length = Some(
                std::str::from_utf8(header.value)
                    .ok()
                    .and_then(|value| value.parse::<usize>().ok())
                    .ok_or("Host 返回了无效的 HTTP 长度。")?,
            );
        } else if header.name.eq_ignore_ascii_case("Transfer-Encoding") {
            if chunked || !header.value.eq_ignore_ascii_case(b"chunked") {
                return Err("Host 返回了不受支持的 HTTP 编码。".into());
            }
            chunked = true;
        }
    }
    if let Some(s) = stage.as_deref_mut() {
        *s = "http_body";
    }
    let body = match (chunked, length) {
        (true, Some(_)) => return Err("Host 返回了冲突的 HTTP 长度。".into()),
        (true, None) => read_chunked(reader, max_body)?,
        (false, Some(length)) if length <= max_body => {
            let mut body = vec![0; length];
            reader.read_exact(&mut body).map_err(io_error)?;
            body
        }
        (false, Some(_)) => return Err("Host 响应的数据过大。".into()),
        (false, None) if status == 204 || status == 304 => Vec::new(),
        (false, None) => {
            let max = u64::try_from(max_body).unwrap_or(u64::MAX);
            let mut body = Vec::new();
            reader
                .take(max.saturating_add(1))
                .read_to_end(&mut body)
                .map_err(io_error)?;
            if body.len() > max_body {
                return Err("Host 响应的数据过大。".into());
            }
            body
        }
    };
    Ok(HttpResponse { status, body })
}

fn read_chunked(reader: &mut impl BufRead, limit: usize) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        read_line(reader, &mut line, 1024)?;
        let size = line[..line.len() - 2]
            .split(|&byte| byte == b';')
            .next()
            .unwrap_or_default();
        let size = std::str::from_utf8(size)
            .ok()
            .and_then(|text| usize::from_str_radix(text, 16).ok())
            .ok_or("Host 返回了无效的 HTTP 分块。")?;
        if size == 0 {
            let mut trailer_limit = HEADER_LIMIT;
            loop {
                line.clear();
                let count = read_line(reader, &mut line, trailer_limit)?;
                if count == 2 {
                    return Ok(body);
                }
                trailer_limit -= count;
            }
        }
        let start = body.len();
        let end = start
            .checked_add(size)
            .filter(|end| *end <= limit)
            .ok_or("Host 响应的数据过大。")?;
        body.resize(end, 0);
        reader.read_exact(&mut body[start..end]).map_err(io_error)?;
        let mut delimiter = [0u8; 2];
        reader.read_exact(&mut delimiter).map_err(io_error)?;
        if &delimiter != b"\r\n" {
            return Err("Host 返回了无效的 HTTP 分块。".into());
        }
    }
}

fn read_line(
    reader: &mut impl BufRead,
    buffer: &mut Vec<u8>,
    limit: usize,
) -> Result<usize, String> {
    let count = reader
        .take(limit as u64)
        .read_until(b'\n', buffer)
        .map_err(io_error)?;
    if count < 2 || !buffer.ends_with(b"\r\n") {
        return Err("Host 返回了超长或不完整的 HTTP 响应。".into());
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_interrupts_a_peer_that_accepts_but_never_replies() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let cancel = AtomicBool::new(false);
        let (ready, waiting) = std::sync::mpsc::channel();
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut client = DeadlineSocket::connect(address, deadline)
            .unwrap()
            .with_cancel(Some(&cancel));
        std::thread::scope(|scope| {
            let peer = scope.spawn(|| {
                let (socket, _) = listener.accept().unwrap();
                ready.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(50));
                cancel.store(true, Ordering::Release);
                // Keep the connection open so EOF cannot be mistaken for cancellation.
                std::thread::sleep(Duration::from_millis(500));
                drop(socket);
            });
            waiting.recv_timeout(Duration::from_secs(1)).unwrap();
            let started = Instant::now();
            let error = client.read(&mut [0]).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
            assert!(started.elapsed() < Duration::from_millis(450));
            peer.join().unwrap();
        });
    }

    #[test]
    fn parses_direct_endpoints() {
        let host = Endpoint::parse(" pc.my-tailnet.ts.net:48089 ").unwrap();
        assert_eq!(host.authority(host.port), "pc.my-tailnet.ts.net:48089");
        assert_eq!(
            Endpoint::parse("2001:db8::1").unwrap().port,
            GAMESTREAM_PORT
        );
        assert_eq!(
            Endpoint::parse("[fe80::1%8]:47990")
                .unwrap()
                .authority(47990),
            "[fe80::1]:47990"
        );
        for invalid in [
            "https://example.org",
            "example.org/host",
            "example.org:0",
            "[example.org]:80",
            "pc\r\nhost",
        ] {
            assert!(Endpoint::parse(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn supports_bounded_chunked_and_length_framing() {
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nAB\r\n1;name=yes\r\nC\r\n0\r\n\r\n";
        assert_eq!(response(&mut &chunked[..], 3).unwrap().body, b"ABC");
        assert!(response(&mut &chunked[..], 2).is_err());
        let contrast =
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n";
        assert!(response(&mut &contrast[..], 10).is_err());
        let shortened = b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\n";
        assert!(response(&mut &shortened[..], 4).is_err());
    }

    #[test]
    fn dual_stack_attempt_deadline_caps_first_address_and_preserves_budget_for_fallback() {
        let now = Instant::now();
        let overall = now + Duration::from_secs(5);
        // First of 2 addresses (e.g. blackholed IPv6) is capped at 2s so IPv4 still gets ~3s.
        let first = attempt_deadline(now, overall, 2);
        assert_eq!(first.duration_since(now), Duration::from_secs(2));
        // Last remaining address gets the full remaining overall deadline.
        let second = attempt_deadline(now + Duration::from_secs(2), overall, 1);
        assert_eq!(second, overall);
        // Four addresses split the 5s budget without starving later addresses.
        let four_first = attempt_deadline(now, overall, 4);
        assert_eq!(four_first.duration_since(now), Duration::from_millis(1250));
    }

    #[test]
    fn io_error_surfaces_rustls_invalid_data_details() {
        let cert_err = io::Error::new(
            io::ErrorKind::InvalidData,
            rustls::Error::InvalidCertificate(rustls::CertificateError::BadSignature),
        );
        assert!(io_error(cert_err).contains("证书校验失败"));

        let corrupt_err = io::Error::new(
            io::ErrorKind::InvalidData,
            rustls::Error::InvalidMessage(rustls::InvalidMessage::InvalidContentType),
        );
        assert!(io_error(corrupt_err).contains("不是有效的 TLS 数据"));

        let dns_err = io::Error::from_raw_os_error(11001);
        let msg = io_error(dns_err);
        assert!(msg.contains("无法解析主机地址"), "got: {msg}");
        assert!(!msg.to_ascii_lowercase().contains("uncategorized"), "got: {msg}");

        let dns_other = dns_or_io_error(io::Error::new(
            io::ErrorKind::Other,
            "failed to lookup address information: No such host is known.",
        ));
        assert!(dns_other.contains("无法解析主机地址"), "got: {dns_other}");
        assert!(!dns_other.to_ascii_lowercase().contains("uncategorized"), "got: {dns_other}");
    }
}
