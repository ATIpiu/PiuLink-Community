use anyhow::{bail, Context, Result};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};

pub const WOL_PACKET_LEN: usize = 102;
pub const DEFAULT_WOL_PORT: u16 = 9;

/// Parses a MAC address in `AA:BB:CC:DD:EE:FF`, `AA-BB-CC-DD-EE-FF`, or `AABBCCDDEEFF` format.
pub fn parse_mac_address(mac: &str) -> Result<[u8; 6]> {
    let cleaned: String = mac
        .trim()
        .chars()
        .filter(|c| !matches!(c, ':' | '-' | '.' | ' '))
        .collect();
    if cleaned.len() != 12 || !cleaned.is_ascii() {
        bail!("invalid MAC address length: expected 12 ASCII hex chars, got '{}'", mac);
    }
    let mut bytes = [0u8; 6];
    for i in 0..6 {
        let slice = &cleaned[i * 2..i * 2 + 2];
        bytes[i] = u8::from_str_radix(slice, 16)
            .with_context(|| format!("invalid hex byte '{}' in MAC '{}'", slice, mac))?;
    }
    if bytes == [0u8; 6] {
        bail!(
            "invalid MAC address '{}': all-zero address is not allowed for WoL",
            mac
        );
    }
    if bytes == [0xFFu8; 6] {
        bail!(
            "invalid MAC address '{}': broadcast address is not allowed for WoL",
            mac
        );
    }
    Ok(bytes)
}

/// Builds a standard 102-byte Wake-on-LAN magic packet (6x 0xFF + 16x MAC).
pub fn build_wol_packet(mac: &str) -> Result<[u8; WOL_PACKET_LEN]> {
    let mac_bytes = parse_mac_address(mac)?;
    let mut packet = [0u8; WOL_PACKET_LEN];
    packet[..6].fill(0xFF);
    for i in 0..16 {
        let start = 6 + i * 6;
        packet[start..start + 6].copy_from_slice(&mac_bytes);
    }
    Ok(packet)
}

/// Sends a Wake-on-LAN magic packet via UDP broadcast/unicast to `target_host:port`.
pub fn send_wol(mac: &str, target_host: &str, port: u16) -> Result<usize> {
    let packet = build_wol_packet(mac)?;
    let host = if target_host.trim().is_empty() {
        "255.255.255.255"
    } else {
        target_host.trim()
    };
    let port = if port == 0 { DEFAULT_WOL_PORT } else { port };

    let target_addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .with_context(|| format!("resolve WOL target {host}:{port}"))?
        .collect();
    if target_addrs.is_empty() {
        bail!("no socket address resolved for WOL target {host}:{port}");
    }

    send_wol_to_addrs(&packet, &target_addrs, |addr, data| {
        let bind_addr = match addr {
            SocketAddr::V4(_) => SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
            SocketAddr::V6(_) => SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
        };
        let socket = UdpSocket::bind(bind_addr).context("bind UDP socket for WOL")?;
        if addr.is_ipv4() {
            socket
                .set_broadcast(true)
                .context("enable SO_BROADCAST on WOL socket")?;
        }
        socket
            .send_to(data, addr)
            .with_context(|| format!("send WOL packet to {addr}"))
    })
}

fn send_wol_to_addrs(
    packet: &[u8; WOL_PACKET_LEN],
    addrs: &[SocketAddr],
    mut send_one: impl FnMut(SocketAddr, &[u8]) -> Result<usize>,
) -> Result<usize> {
    let mut sent = None;
    let mut last_error = None;
    for &addr in addrs {
        match send_one(addr, packet) {
            Ok(bytes) => {
                if sent.is_none() {
                    sent = Some(bytes);
                }
            }
            Err(err) => last_error = Some(err),
        }
    }
    if let Some(bytes) = sent {
        Ok(bytes)
    } else {
        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no WOL target addresses")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_wol_tries_all_resolved_addresses_and_succeeds_if_any_succeeds() {
        let packet = build_wol_packet("AA:BB:CC:DD:EE:FF").unwrap();
        let addrs = vec![
            SocketAddr::from((Ipv6Addr::LOCALHOST, 9)),
            SocketAddr::from((Ipv4Addr::LOCALHOST, 9)),
        ];
        let mut attempted = Vec::new();
        let sent = send_wol_to_addrs(&packet, &addrs, |addr, data| {
            attempted.push(addr);
            if addr.is_ipv6() {
                bail!("ipv6 unreachable");
            }
            Ok(data.len())
        })
        .unwrap();
        assert_eq!(sent, WOL_PACKET_LEN);
        assert_eq!(attempted, addrs);
    }

    #[test]
    fn parse_mac_rejects_all_zero_and_broadcast_addresses() {
        for zero in ["00:00:00:00:00:00", "00-00-00-00-00-00", "000000000000"] {
            let err = parse_mac_address(zero).unwrap_err();
            assert!(
                err.to_string().contains("all-zero"),
                "unexpected error for {zero}: {err}"
            );
        }
        for bcast in [
            "ff:ff:ff:ff:ff:ff",
            "FF:FF:FF:FF:FF:FF",
            "FF-FF-FF-FF-FF-FF",
            "ffffffffffff",
        ] {
            let err = parse_mac_address(bcast).unwrap_err();
            assert!(
                err.to_string().contains("broadcast"),
                "unexpected error for {bcast}: {err}"
            );
        }
    }
}
