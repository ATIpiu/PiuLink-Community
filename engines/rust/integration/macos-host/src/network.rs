use crate::listener::HostAddress;
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    io,
    net::{IpAddr, SocketAddr, TcpListener},
};

pub(crate) fn listen(address: SocketAddr, reuse_address: bool) -> io::Result<TcpListener> {
    let socket = Socket::new(
        Domain::for_address(address),
        Type::STREAM,
        Some(Protocol::TCP),
    )?;
    if let SocketAddr::V6(address) = address {
        socket.set_only_v6(!address.ip().is_unspecified())?;
    }
    if reuse_address {
        socket.set_reuse_address(true)?;
    }
    socket.bind(&address.into())?;
    socket.listen(if reuse_address { 16 } else { 128 })?;
    Ok(socket.into())
}

/// The client obtains the interface scope from its own route to the Host.
pub(crate) fn rtsp_authority(address: HostAddress, port: u16) -> SocketAddr {
    SocketAddr::new(address.ip(), port)
}

pub(crate) fn address_text(address: HostAddress) -> String {
    match address.with_port(0) {
        SocketAddr::V6(scoped) if scoped.scope_id() != 0 => {
            format!("{}%{}", scoped.ip(), scoped.scope_id())
        }
        plain => plain.ip().to_string(),
    }
}

pub(crate) fn loopback_v4() -> HostAddress {
    SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 0).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr, TcpStream};

    #[test]
    fn wildcard_ipv6_accepts_both_families_and_canonicalizes_mapped_addresses() {
        let listener = listen((Ipv6Addr::UNSPECIFIED, 0).into(), false).unwrap();
        let port = listener.local_addr().unwrap().port();
        for ip in [
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
        ] {
            let _client = TcpStream::connect((ip, port)).unwrap();
            let (accepted, peer) = listener.accept().unwrap();
            assert_eq!(HostAddress::from(peer).ip(), ip);
            assert_eq!(HostAddress::from(accepted.local_addr().unwrap()).ip(), ip);
        }
    }

    #[test]
    fn explicit_loopback_bind_stays_on_its_own_address_family() {
        let v4 = listen((Ipv4Addr::LOCALHOST, 0).into(), false).unwrap();
        let port = v4.local_addr().unwrap().port();
        let v6 = listen((Ipv6Addr::LOCALHOST, port).into(), false).unwrap();
        assert_eq!(
            v4.local_addr().unwrap().ip(),
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        );
        assert_eq!(
            v6.local_addr().unwrap().ip(),
            IpAddr::V6(Ipv6Addr::LOCALHOST)
        );
    }

    #[test]
    fn rtsp_url_brackets_ipv6_and_keeps_scope_local_to_the_host() {
        let address = "fe80::123%4".parse().unwrap();
        assert_eq!(address_text(address), "fe80::123%4");
        assert_eq!(
            rtsp_authority(address, 48010).to_string(),
            "[fe80::123]:48010"
        );
    }
}
