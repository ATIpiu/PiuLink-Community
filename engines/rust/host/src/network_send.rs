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
        // The negotiated rate is an average. Leave half the frame period
        // for encoding, repair, scheduling jitter and scene changes.
        let wire_ns = wire_bytes as u64 * 8_000_000 / (2 * u64::from(kbps.max(1)));
        // A keyframe may greatly exceed a frame's usual byte budget. Give
        // it up to two frame periods before the next frame can begin.
        let frame_ns = 2_000_000_000 / u64::from(fps.max(1));
        let interval_ns = wire_ns.min(frame_ns / u64::from(shards.max(1))).max(1);
        Self {
            batch_size: (1_000_000 / interval_ns).clamp(1, 16) as usize,
            interval: Duration::from_nanos(interval_ns),
        }
    }
}

#[cfg(test)]
mod pacing_tests {
    use super::*;

    #[test]
    fn spaces_ordinary_frames_and_bounds_keyframe_delay() {
        let normal = LinkPacing::new(1400, 100, 75_000, 60);
        assert_eq!(normal.interval.as_nanos(), 74666);
        assert_eq!(normal.batch_size, 13);
        let keyframe = LinkPacing::new(1400, 800, 75_000, 60);
        assert!(keyframe.interval * 800 <= Duration::from_secs(1) / 30);
        assert!(keyframe.interval * 800 >= Duration::from_millis(33));
        assert_eq!(LinkPacing::new(1400, 1, 1000, 30).batch_size, 1);
    }
}
pub fn send(
    socket: &UdpSocket,
    source: IpAddr,
    target: SocketAddr,
    packets: &[Vec<u8>],
) -> Result<()> {
    if let (IpAddr::V4(src), SocketAddr::V4(dst)) = (source, target) {
        if crate::udp::send_ipv4(socket, dst, src, packets) {
            return Ok(());
        }
    }
    // If the adapter rejects segmented sends, preserve the sealed bytes and sequence.
    for packet in packets {
        let deadline = Instant::now() + Duration::from_millis(50);
        loop {
            match socket.send_to(packet, target) {
                Ok(n) => {
                    ensure!(n == packet.len(), "incomplete video datagram");
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(1))
                }
                Err(e) => return Err(e).context("sending video datagram"),
            }
        }
    }
    Ok(())
}
