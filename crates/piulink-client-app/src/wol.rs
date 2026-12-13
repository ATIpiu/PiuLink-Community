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

    let target_addr = (host, port)
        .to_socket_addrs()
        .with_context(|| format!("resolve WOL target {host}:{port}"))?
        .next()
        .with_context(|| format!("no socket address resolved for WOL target {host}:{port}"))?;

    let bind_addr = match target_addr {
        SocketAddr::V4(_) => SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)),
        SocketAddr::V6(_) => SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
    };

    let socket = UdpSocket::bind(bind_addr).context("bind UDP socket for WOL")?;
    if target_addr.is_ipv4() {
        socket
            .set_broadcast(true)
            .context("enable SO_BROADCAST on WOL socket")?;
    }
    let sent = socket
        .send_to(&packet, target_addr)
        .with_context(|| format!("send WOL packet to {target_addr}"))?;
    Ok(sent)
}
