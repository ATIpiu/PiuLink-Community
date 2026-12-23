use anyhow::{ensure, Context, Result};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    fmt, io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6, TcpListener},
};

#[path = "../../integration/wire/host_address.rs"]
mod address;
use address::parse_address;
pub use address::HostAddress;

#[derive(Clone, Copy, Debug)]
pub struct Bind {
    address: SocketAddr,
    dual_stack: bool,
}

impl Bind {
    pub fn configured(config: &str) -> Result<Self> {
        let family = crate::engine_config::option(config, "address_family");
        let bind_address = crate::engine_config::option(config, "bind_address");
        let both = match family.as_deref() {
            Some("ipv4") => false,
            Some("both") => true,
            Some(_) => false,
            None => match &bind_address {
                Some(value) => parse_address(value)
                    .context("invalid bind_address")?
                    .is_ipv6(),
                None => true,
            },
        };
        let address = match bind_address {
            Some(value) => parse_address(&value).context("invalid bind_address")?,
            None => SocketAddr::new(
                if both {
                    Ipv6Addr::UNSPECIFIED.into()
                } else {
                    Ipv4Addr::UNSPECIFIED.into()
                },
                0,
            ),
        };
        ensure!(
            address.is_ipv6() == both,
            "bind_address does not match address_family"
        );
        Ok(Self {
            address,
            dual_stack: both,
        })
    }

    pub fn development(address: &str) -> Result<Self> {
        let address = parse_address(address).context("invalid PIULINK_BIND_ADDRESS")?;
        let ip = HostAddress::from(address).ip();
        ensure!(
            !ip.is_unspecified() && !ip.is_multicast(),
            "select a specific local interface address"
        );
        // Existing standalone runs expose exactly the requested address.
        Ok(Self {
            address: HostAddress::from(address).with_port(0),
            dual_stack: false,
        })
    }

    pub fn is_loopback(self) -> bool {
        HostAddress::from(self.address).ip().is_loopback()
    }

    pub fn is_ipv4_loopback(self) -> bool {
        self.address.is_ipv4() && self.is_loopback()
    }

    pub fn upnp_ipv4(self) -> Option<Ipv4Addr> {
        match HostAddress::from(self.address).ip() {
            IpAddr::V4(ip) => {
                let [a, b, _, _] = ip.octets();
                let is_benchmark_or_fake = a == 198 && matches!(b, 18 | 19);
                (!ip.is_loopback()
                    && !ip.is_link_local()
                    && !ip.is_multicast()
                    && !ip.is_broadcast()
                    && !is_benchmark_or_fake)
                    .then_some(ip)
            }
            IpAddr::V6(ip) if self.dual_stack && ip.is_unspecified() => Some(Ipv4Addr::UNSPECIFIED),
            _ => None,
        }
    }

    pub fn upnp_ipv6(self) -> Option<SocketAddrV6> {
        match self.address {
            SocketAddr::V6(address) if self.dual_stack && address.ip().is_unspecified() => {
                Some(address)
            }
            SocketAddr::V6(address) if crate::upnp_v6::is_global(*address.ip()) => Some(address),
            _ => None,
        }
    }

    pub fn tcp(self, port: u16) -> io::Result<TcpListener> {
        let mut address = self.address;
        address.set_port(port);
        if !self.dual_stack {
            return TcpListener::bind(address);
        }
        match bind_dual_stack_tcp(address) {
            Ok(listener) => Ok(listener),
            Err(error)
                if address.ip().is_unspecified() && is_ipv6_unavailable_error(&error) =>
            {
                eprintln!(
                    "Dual-stack IPv6 bind on {address} unavailable ({error}); falling back to 0.0.0.0:{port}"
                );
                TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
            }
            Err(error) => Err(error),
        }
    }
}

fn bind_dual_stack_tcp(address: SocketAddr) -> io::Result<TcpListener> {
    let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_only_v6(false)?;
    socket.bind(&address.into())?;
    socket.listen(4096)?;
    Ok(socket.into())
}

fn is_ipv6_unavailable_error(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::AddrNotAvailable | io::ErrorKind::Unsupported
    ) {
        return true;
    }
    #[cfg(windows)]
    if matches!(error.raw_os_error(), Some(10043 | 10044 | 10047 | 10049)) {
        return true;
    }
    #[cfg(unix)]
    if matches!(
        error.raw_os_error(),
        Some(libc::EAFNOSUPPORT | libc::EPROTONOSUPPORT | libc::EADDRNOTAVAIL)
    ) {
        return true;
    }
    false
}

impl fmt::Display for Bind {
    fn fmt(&self, writer: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.address {
            SocketAddr::V4(address) => write!(writer, "{}", address.ip()),
            SocketAddr::V6(address) if address.scope_id() != 0 => {
                write!(writer, "{}%{}", address.ip(), address.scope_id())
            }
            SocketAddr::V6(address) => write!(writer, "{}", address.ip()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;
    use std::time::Duration;

    #[test]
    fn binding_selection_defaults_to_dual_stack_and_honors_explicit_overrides() {
        let default_bind = Bind::configured("").unwrap();
        assert_eq!(default_bind.address, "[::]:0".parse().unwrap());
        assert!(default_bind.dual_stack);

        for config in ["address_family = ipv4", "address_family = invalid"] {
            let bind = Bind::configured(config).unwrap();
            assert_eq!(bind.address, "0.0.0.0:0".parse().unwrap());
            assert!(!bind.dual_stack);
        }
        let bind = Bind::configured("address_family = both").unwrap();
        assert_eq!(bind.address, "[::]:0".parse().unwrap());
        assert!(bind.dual_stack);
        let bind = Bind::configured("address_family=both\nbind_address=fe80::1%11").unwrap();
        assert_eq!(bind.address, "[fe80::1%11]:0".parse().unwrap());
        let bind_v4_only = Bind::configured("bind_address=127.0.0.1").unwrap();
        assert_eq!(bind_v4_only.address, "127.0.0.1:0".parse().unwrap());
        assert!(!bind_v4_only.dual_stack);
        for config in [
            "address_family=both\nbind_address=127.0.0.1",
            "address_family=ipv4\nbind_address=::1",
            "address_family=both\nbind_address=invalid",
        ] {
            assert!(Bind::configured(config).is_err());
        }
        assert!(Bind::development("::").is_err());
        assert!(Bind::development("0.0.0.0").is_err());
        assert!(Bind::development("::ffff:127.0.0.1").unwrap().is_loopback());
    }

    #[test]
    fn one_tcp_listener_accepts_both_families_with_canonical_endpoints() {
        let listener = Bind::configured("address_family=both")
            .unwrap()
            .tcp(0)
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        for ip in [
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
        ] {
            let client = TcpStream::connect((ip, port)).unwrap();
            let (server, peer) = listener.accept().unwrap();
            assert_eq!(HostAddress::from(peer).ip(), ip);
            let local = HostAddress::from(server.local_addr().unwrap());
            assert_eq!(local.with_port(port), SocketAddr::new(ip, port));
            assert_eq!(local.advertised_ipv4(), Ipv4Addr::LOCALHOST);
            assert_eq!(peer.port(), client.local_addr().unwrap().port());
        }
    }

    #[test]
    fn ipv4_only_never_accepts_an_ipv6_connection() {
        let listener = Bind::configured("bind_address=127.0.0.1")
            .unwrap()
            .tcp(0)
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(TcpStream::connect_timeout(
            &SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port),
            Duration::from_millis(250)
        )
        .is_err());
        let client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        assert_eq!(listener.accept().unwrap().1, client.local_addr().unwrap());
    }

    #[test]
    fn upnp_only_uses_non_loopback_ipv4_listener_bindings() {
        assert_eq!(
            Bind::configured("").unwrap().upnp_ipv4(),
            Some(Ipv4Addr::UNSPECIFIED)
        );
        assert_eq!(
            Bind::configured("address_family=both").unwrap().upnp_ipv4(),
            Some(Ipv4Addr::UNSPECIFIED)
        );
        assert_eq!(
            Bind::development("192.0.2.2").unwrap().upnp_ipv4(),
            Some(Ipv4Addr::new(192, 0, 2, 2))
        );
        assert_eq!(Bind::development("127.0.0.1").unwrap().upnp_ipv4(), None);
        assert_eq!(Bind::development("169.254.1.2").unwrap().upnp_ipv4(), None);
        assert_eq!(Bind::development("198.18.0.1").unwrap().upnp_ipv4(), None);
        assert_eq!(Bind::development("198.19.255.254").unwrap().upnp_ipv4(), None);
        assert_eq!(Bind::development("2001:db8::2").unwrap().upnp_ipv4(), None);
    }

    #[test]
    fn upnp_v6_requires_a_wildcard_dual_stack_or_global_ipv6_listener() {
        assert!(Bind::configured("address_family=ipv4")
            .unwrap()
            .upnp_ipv6()
            .is_none());
        assert!(Bind::configured("")
            .unwrap()
            .upnp_ipv6()
            .unwrap()
            .ip()
            .is_unspecified());
        assert!(Bind::configured("address_family=both")
            .unwrap()
            .upnp_ipv6()
            .unwrap()
            .ip()
            .is_unspecified());
        assert_eq!(
            Bind::development("2001:db8::2").unwrap().upnp_ipv6(),
            Some("[2001:db8::2]:0".parse().unwrap())
        );
        for address in ["::1", "fd00::1", "fe80::1%10", "::ffff:192.0.2.2", "2001:2::1"] {
            assert!(Bind::development(address).unwrap().upnp_ipv6().is_none());
        }
    }

    #[test]
    fn scoped_media_and_launch_endpoints_retain_the_interface() {
        let destination: HostAddress = "fe80::1234%11".parse().unwrap();
        assert_eq!(
            destination.with_port(48010).to_string(),
            "[fe80::1234%11]:48010"
        );
        assert_eq!(destination.advertised_ipv4(), Ipv4Addr::LOCALHOST);
        assert_ne!(destination, "fe80::1234%12".parse().unwrap());
        let mapped: HostAddress = "::ffff:192.0.2.8".parse().unwrap();
        assert_eq!(mapped.with_port(48010).to_string(), "192.0.2.8:48010");
        assert_eq!(mapped.advertised_ipv4().to_string(), "192.0.2.8");
    }
}
