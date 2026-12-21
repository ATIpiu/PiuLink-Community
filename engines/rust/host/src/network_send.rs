use anyhow::{ensure, Context, Result};
pub use crate::windows_timer::Timer;
use std::{
    io,
    net::{IpAddr, SocketAddr, UdpSocket},
    thread,
    time::{Duration, Instant},
};

pub struct LinkPacing {
    pub batch_size: usize,
    pub interval: Duration,
}

impl LinkPacing {
    pub fn new(wire_bytes: usize, shards: u32, kbps: u32, fps: u32) -> Self {
        // The negotiated rate is an average. Allow 4x pacing headroom so
        // bursts do not stretch excessively while keeping WAN/NAT queues from
        // overflowing on large keyframes.
        let wire_ns = wire_bytes as u64 * 8_000_000 / (4 * u64::from(kbps.max(1)));
        // On WAN / lower bitrates, never compress large IDR bursts into <=8 ms
        // (which blasts 700+ Mbps into residential uplinks); bound pathological
        // stalls to max(3 frame periods, 50 ms). On high-rate LAN links
        // (>= 30 Mbps), tighten max_spread_ns to one frame period so 120fps
        // IDRs do not stall the transmit queue for 50 ms.
        let frame_period_ns = 1_000_000_000 / u64::from(fps.max(1));
        let max_spread_ns = if kbps >= 30_000 {
            frame_period_ns
        } else if kbps >= 12_000 {
            (frame_period_ns * 2).min(24_000_000)
        } else {
            (frame_period_ns * 3).min(40_000_000)
        };
        let interval_ns = wire_ns.min(max_spread_ns / u64::from(shards.max(1))).max(1);
        // Keep WAN micro-bursts <= 8 packets (~11 KB) for shallow Wi-Fi/NAT
        // queues, while allowing up to 32 packets on high-rate LAN pacing
        // (interval < 50 us) so timer waits stay near >= 0.5 ms.
        let max_batch = if interval_ns < 50_000 { 32 } else { 8 };
        Self {
            batch_size: (500_000 / interval_ns).clamp(1, max_batch) as usize,
            interval: Duration::from_nanos(interval_ns),
        }
    }
}

#[cfg(test)]
mod pacing_tests {
    use super::*;

    #[test]
    fn spaces_ordinary_frames_and_bounds_keyframe_delay() {
        // High-rate LAN normal frame uses larger batches (>= 0.5ms pacing interval) up to 32.
        let normal = LinkPacing::new(1400, 100, 75_000, 60);
        assert_eq!(normal.interval.as_nanos(), 37_333);
        assert_eq!(normal.batch_size, 13);
        assert!(normal.interval * normal.batch_size as u32 >= Duration::from_micros(450));

        // High-rate LAN 60fps & 120fps IDRs stay bounded within one frame period (no 50ms stall).
        let lan_idr_60 = LinkPacing::new(1400, 800, 75_000, 60);
        assert!(lan_idr_60.interval * 800 <= Duration::from_nanos(1_000_000_000 / 60));
        assert!(lan_idr_60.batch_size > 8 && lan_idr_60.batch_size <= 32);

        let lan_idr_120 = LinkPacing::new(1400, 800, 75_000, 120);
        assert!(lan_idr_120.interval * 800 <= Duration::from_nanos(1_000_000_000 / 120));
        assert_eq!(lan_idr_120.batch_size, 32);

        // 500-shard IDR at 15 Mbps WAN must stay bounded (no 50 ms stall).
        let wan_idr = LinkPacing::new(1072, 500, 15_000, 60);
        assert!(wan_idr.interval * 500 <= Duration::from_millis(24));
        assert!(wan_idr.interval * 500 >= Duration::from_millis(20));
        assert!(wan_idr.batch_size <= 16);
        assert_eq!(LinkPacing::new(1400, 1, 1000, 30).batch_size, 1);
    }

    #[test]
    #[ignore = "run Windows socket integration explicitly in Sandbox"]
    fn windows_sandbox_ipv6_video_batch_preserves_source_packets_and_fallback() {
        assert_eq!(
            std::env::var("USERNAME").as_deref(),
            Ok("WDAGUtilityAccount")
        );
        let tx = UdpSocket::bind("[::]:0").unwrap();
        let rx = UdpSocket::bind("[::1]:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let source = "::1".parse().unwrap();
        let target = rx.local_addr().unwrap();
        let verify = |packets: &[Vec<u8>]| {
            for packet in packets {
                let mut received = [0; 1500];
                let (count, sender) = rx.recv_from(&mut received).unwrap();
                assert_eq!(sender.ip(), source);
                assert_eq!(sender.port(), tx.local_addr().unwrap().port());
                assert_eq!(&received[..count], packet);
            }
        };

        let single = [vec![9; 1200]];
        assert!(crate::udp::send_datagrams(&tx, source, target, &single));
        verify(&single);

        let batch = [vec![1; 1200], vec![2; 1200], vec![3; 1200]];
        let segmented = crate::udp::send_datagrams(&tx, source, target, &batch);
        println!("Windows accepted IPv6 UDP segmentation: {segmented}");
        if segmented {
            verify(&batch);
        }
        send(&tx, source, target, &batch).unwrap();
        verify(&batch);

        let unequal = [vec![4; 1200], vec![5; 1299]];
        assert!(!crate::udp::send_datagrams(&tx, source, target, &unequal));
        send(&tx, source, target, &unequal).unwrap();
        verify(&unequal);
    }
}
pub(crate) fn is_transient_udp_send_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock
            | io::ErrorKind::Interrupted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::NetworkDown
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
    ) || matches!(
        error.raw_os_error(),
        Some(996 | 997 | 10035 | 10036 | 10037 | 10050 | 10051 | 10052 | 10053 | 10054 | 10055 | 10061 | 10065)
    )
}

pub fn send_one(
    socket: &UdpSocket,
    source: IpAddr,
    target: SocketAddr,
    packet: &[u8],
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_millis(50);
    loop {
        if crate::udp::send_datagram(socket, source, target, packet) {
            return Ok(());
        }
        let wsa = unsafe { windows_sys::Win32::Networking::WinSock::WSAGetLastError() };
        if wsa == windows_sys::Win32::Networking::WinSock::WSAEWOULDBLOCK
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(1));
            continue;
        }
        match socket.send_to(packet, target) {
            Ok(n) => {
                ensure!(n == packet.len(), "incomplete video datagram");
                return Ok(());
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(1))
            }
            Err(e) if is_transient_udp_send_error(&e) => return Ok(()),
            Err(e) => return Err(e).context("sending video datagram"),
        }
    }
}

pub fn send_slab(
    socket: &UdpSocket,
    source: IpAddr,
    target: SocketAddr,
    slab: &[u8],
    stride: usize,
    lengths: &[usize],
    uso_supported: &mut Option<bool>,
) -> Result<()> {
    if lengths.is_empty() {
        return Ok(());
    }
    let first = lengths[0];
    let uniform = first > 0 && lengths.len() <= 64 && lengths.iter().all(|&l| l == first);
    if uniform && *uso_supported != Some(false) {
        if lengths.len() == 1 {
            if crate::udp::send_datagram(socket, source, target, &slab[..first]) {
                return Ok(());
            }
        } else if first == stride {
            if crate::udp::send_slab_datagrams(socket, source, target, slab, first, lengths.len()) {
                *uso_supported = Some(true);
                return Ok(());
            }
            let wsa = unsafe { windows_sys::Win32::Networking::WinSock::WSAGetLastError() };
            if matches!(
                wsa,
                windows_sys::Win32::Networking::WinSock::WSAEOPNOTSUPP
                    | windows_sys::Win32::Networking::WinSock::WSAEINVAL
                    | windows_sys::Win32::Networking::WinSock::WSAENOPROTOOPT
            ) {
                *uso_supported = Some(false);
            }
        }
    }
    for (i, &len) in lengths.iter().enumerate() {
        let start = i * stride;
        send_one(socket, source, target, &slab[start..start + len])?;
    }
    Ok(())
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn send(
    socket: &UdpSocket,
    source: IpAddr,
    target: SocketAddr,
    packets: &[Vec<u8>],
) -> Result<()> {
    if crate::udp::send_datagrams(socket, source, target, packets) {
        return Ok(());
    }
    // If the adapter rejects segmented sends, preserve the sealed bytes, sequence, and source IP.
    for packet in packets {
        send_one(socket, source, target, packet)?;
    }
    Ok(())
}

#[cfg(test)]
mod transient_send_tests {
    use super::*;

    #[test]
    fn transient_udp_send_errors_are_classified_for_drop() {
        for code in [10050, 10051, 10052, 10053, 10054, 10055, 10061, 10065] {
            assert!(is_transient_udp_send_error(&io::Error::from_raw_os_error(
                code
            )));
        }
        assert!(is_transient_udp_send_error(&io::Error::new(
            io::ErrorKind::WouldBlock,
            "would block"
        )));
        assert!(!is_transient_udp_send_error(&io::Error::new(
            io::ErrorKind::InvalidInput,
            "fatal"
        )));
    }
}
