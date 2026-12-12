use std::net::{IpAddr, Ipv6Addr, SocketAddr, SocketAddrV6};

use rustls::pki_types::ServerName;

pub const GAMESTREAM_PORT: u16 = 48989;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Endpoint {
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
            let all_numeric_tld = hostname
                .rsplit('.')
                .next()
                .is_some_and(|tld| !tld.is_empty() && tld.bytes().all(|b| b.is_ascii_digit()));
            if hostname.is_empty()
                || hostname.len() > 253
                || all_numeric_tld
                || hostname.split('.').any(|label| {
                    label.is_empty()
                        || label.len() > 63
                        || label.starts_with('-')
                        || label.ends_with('-')
                        || !label
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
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
            let ip = self.host.split('%').next().unwrap_or(&self.host);
            format!("[{ip}]:{port}")
        } else {
            format!("{}:{port}", self.host)
        }
    }

    pub fn server_name(&self) -> Result<ServerName<'static>, String> {
        let name = self.host.split('%').next().unwrap_or(&self.host);
        ServerName::try_from(name.to_owned()).map_err(|_| "主机名无法用于安全连接。".to_owned())
    }
}

pub fn ipv6_address(input: &str, port: u16) -> Option<SocketAddr> {
    let (ip, scope) = match input.split_once('%') {
        Some((ip, scope)) => {
            let addr = ip.parse::<Ipv6Addr>().ok()?;
            let zone = if let Ok(id) = scope.parse::<u32>() {
                id
            } else {
                #[cfg(unix)]
                {
                    let c_name = std::ffi::CString::new(scope).ok()?;
                    extern "C" {
                        fn if_nametoindex(ifname: *const std::ffi::c_char) -> u32;
                    }
                    let id = unsafe { if_nametoindex(c_name.as_ptr()) };
                    if id == 0 {
                        return None;
                    }
                    id
                }
                #[cfg(not(unix))]
                {
                    return None;
                }
            };
            (addr, zone)
        }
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
