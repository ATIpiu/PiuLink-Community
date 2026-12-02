use rustls::pki_types::ServerName;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{IpAddr, Ipv6Addr, SocketAddr, SocketAddrV6, TcpStream, ToSocketAddrs},
    time::Instant,
};

const GAMESTREAM_PORT: u16 = 47989;
const HEADER_LIMIT: usize = 32 * 1024;

pub(super) struct Endpoint {
    pub host: String,
    pub port: u16,
}

impl Endpoint {
    pub fn parse(input: &str) -> Result<Self, String> {
        let input = input.trim();
        let (host, port) = if let Some(ipv6) = input.strip_prefix('[') {
            let (host, suffix) = ipv6.split_once(']').ok_or("IPv6 地址缺少右方括号。")?;
            if ipv6_address(host, GAMESTREAM_PORT).is_none() {
                return Err("IPv6 地址无效。".into());
            }
            let port = if suffix.is_empty() {
                GAMESTREAM_PORT
            } else {
                parse_port(suffix.strip_prefix(':').ok_or("主机端口无效。")?)?
            };
            (host, port)
        } else if ipv6_address(input, GAMESTREAM_PORT).is_some() {
            (input, GAMESTREAM_PORT)
        } else if let Some((host, port)) = input.rsplit_once(':') {
            (host, parse_port(port)?)
        } else {
            (input, GAMESTREAM_PORT)
        };
        if host.parse::<IpAddr>().is_err() && ipv6_address(host, port).is_none() {
            let hostname = host.strip_suffix('.').unwrap_or(host);
            if hostname.is_empty()
                || hostname.len() > 253
                || hostname.split('.').any(|label| {
                    label.is_empty()
                        || label.len() > 63
                        || label.starts_with('-')
                        || label.ends_with('-')
                        || !label.bytes().all(|byte| {
                            byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
                        })
                })
            {
                return Err("请输入有效的主机名、IPv4 或 IPv6 地址。".into());
            }
        }
        Ok(Self {
            host: host.to_owned(),
            port,
        })
    }

    pub fn authority(&self, port: u16) -> String {
        if self.host.contains(':') {
            // An interface scope is only meaningful on the originating machine.
            let ip = self.host.split('%').next().unwrap_or(&self.host);
            format!("[{ip}]:{port}")
        } else {
            format!("{}:{port}", self.host)
        }
    }

    #[cfg(windows)]
    pub fn moonlight_target(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == GAMESTREAM_PORT {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }

    pub fn server_name(&self) -> Result<ServerName<'static>, String> {
        let name = self.host.split('%').next().unwrap_or(&self.host);
        ServerName::try_from(name.to_owned()).map_err(|_| "主机名无法用于安全连接。".to_owned())
    }

    pub fn connect(&self, deadline: Instant) -> Result<DeadlineSocket, String> {
        if let Some(addr) = ipv6_address(&self.host, self.port) {
            return DeadlineSocket::connect(addr, deadline);
        }
        let mut last_error = "找不到此主机的网络地址。".to_owned();
        for address in (self.host.as_str(), self.port)
            .to_socket_addrs()
            .map_err(io_error)?
        {
            match DeadlineSocket::connect(address, deadline) {
                Ok(stream) => return Ok(stream),
                Err(error) => last_error = error,
            }
        }
        Err(last_error)
    }
}

fn ipv6_address(input: &str, port: u16) -> Option<SocketAddr> {
    let (ip, scope) = match input.split_once('%') {
        Some((ip, scope)) => (ip.parse::<Ipv6Addr>().ok()?, scope.parse::<u32>().ok()?),
        None => (input.parse::<Ipv6Addr>().ok()?, 0),
    };
    Some(SocketAddr::V6(SocketAddrV6::new(ip, port, 0, scope)))
}

fn parse_port(value: &str) -> Result<u16, String> {
    value
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| "主机端口无效。".into())
}

pub(super) struct DeadlineSocket {
    socket: TcpStream,
    deadline: Instant,
}

impl DeadlineSocket {
    pub fn connect(addr: SocketAddr, deadline: Instant) -> Result<Self, String> {
        let socket = TcpStream::connect_timeout(&addr, remaining(deadline).map_err(io_error)?)
            .map_err(io_error)?;
        Ok(Self { socket, deadline })
    }

    pub fn peer_addr(&self) -> Result<SocketAddr, String> {
        self.socket.peer_addr().map_err(io_error)
    }

    pub fn set_deadline(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }

    pub fn into_inner(self) -> TcpStream {
        self.socket
    }
}

impl Read for DeadlineSocket {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.socket
            .set_read_timeout(Some(remaining(self.deadline)?))?;
        self.socket.read(buffer)
    }
}

impl Write for DeadlineSocket {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.socket
            .set_write_timeout(Some(remaining(self.deadline)?))?;
        self.socket.write(buffer)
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

pub(super) fn io_error(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => "等待 Host 响应超时。".into(),
        io::ErrorKind::ConnectionRefused => "Host 拒绝了连接，请确认对方已开启 PiuLink。".into(),
        io::ErrorKind::UnexpectedEof => "Host 提前关闭了连接。".into(),
        _ => format!("无法连接 Host（{}）。", error.kind()),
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
    if !matches!(method, "GET" | "POST" | "PUT" | "DELETE")
        || !path.starts_with('/')
        || path.starts_with("//")
        || !path.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err("Host 请求参数无效。".into());
    }

    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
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
    stream.write_all(request.as_bytes()).map_err(io_error)?;
    stream.write_all(body).map_err(io_error)?;
    stream.flush().map_err(io_error)?;
    response(&mut BufReader::new(stream), max_body)
}

fn response(reader: &mut impl BufRead, max_body: usize) -> Result<HttpResponse, String> {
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
}
