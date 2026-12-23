//! Lock-free, cache-line-aligned flight recorder for hot-path audio/video threads.
//!
//! No heap allocations, no locks, no string formatting on real-time threads.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};

/// Cache-line-aligned atomic counters shared between real-time pipelines and the
/// 1Hz telemetry snapshot reporter.
#[repr(C, align(64))]
pub struct PipelineMetrics {
    // Capture / encode (Host)
    pub capture_frames: AtomicU64,
    pub encode_frames: AtomicU64,
    pub encode_idr_frames: AtomicU64,
    pub encode_drops: AtomicU64,
    pub encode_time_us_total: AtomicU64,
    pub encode_time_us_max: AtomicU64,
    // Tunnel / QUIC
    pub tx_drop_full: AtomicU64,
    pub rx_drop_oversized: AtomicU64,
    // Client UDP RX / FEC / Decode / Render
    pub rx_pkts: AtomicU64,
    pub fec_ok: AtomicU64,
    pub fec_fail: AtomicU64,
    pub expired_frames: AtomicU64,
    pub decode_q_drops: AtomicU64,
    pub decode_errors: AtomicU64,
    pub idr_req_sent: AtomicU64,
    pub idr_req_dropped: AtomicU64,
    pub present_frames: AtomicU64,
    pub present_drops: AtomicU64,
    // Input / control
    pub ctrl_enqueue_drops: AtomicU64,
    // Audio / Mic
    pub audio_underruns: AtomicU64,
    pub audio_xrun_trims: AtomicU64,
    pub audio_decrypt_failures: AtomicU64,
    pub mic_drops: AtomicU64,
    // Latest platform error codes
    pub last_video_err: AtomicI32,
    pub last_audio_err: AtomicI32,
    pub last_udp_errno: AtomicI32,
    pub last_codec_resets: AtomicU64,
    pub last_aaudio_rc: AtomicI32,
}

impl Default for PipelineMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl PipelineMetrics {
    pub const fn new() -> Self {
        Self {
            capture_frames: AtomicU64::new(0),
            encode_frames: AtomicU64::new(0),
            encode_idr_frames: AtomicU64::new(0),
            encode_drops: AtomicU64::new(0),
            encode_time_us_total: AtomicU64::new(0),
            encode_time_us_max: AtomicU64::new(0),
            tx_drop_full: AtomicU64::new(0),
            rx_drop_oversized: AtomicU64::new(0),
            rx_pkts: AtomicU64::new(0),
            fec_ok: AtomicU64::new(0),
            fec_fail: AtomicU64::new(0),
            expired_frames: AtomicU64::new(0),
            decode_q_drops: AtomicU64::new(0),
            decode_errors: AtomicU64::new(0),
            idr_req_sent: AtomicU64::new(0),
            idr_req_dropped: AtomicU64::new(0),
            present_frames: AtomicU64::new(0),
            present_drops: AtomicU64::new(0),
            ctrl_enqueue_drops: AtomicU64::new(0),
            audio_underruns: AtomicU64::new(0),
            audio_xrun_trims: AtomicU64::new(0),
            audio_decrypt_failures: AtomicU64::new(0),
            mic_drops: AtomicU64::new(0),
            last_video_err: AtomicI32::new(0),
            last_audio_err: AtomicI32::new(0),
            last_udp_errno: AtomicI32::new(0),
            last_codec_resets: AtomicU64::new(0),
            last_aaudio_rc: AtomicI32::new(0),
        }
    }

    /// Update `encode_time_us_max` using a lock-free relaxed CAS loop.
    #[inline]
    pub fn record_encode_time_us(&self, us: u64) {
        self.encode_time_us_total.fetch_add(us, Ordering::Relaxed);
        let mut cur = self.encode_time_us_max.load(Ordering::Relaxed);
        while us > cur {
            match self.encode_time_us_max.compare_exchange_weak(
                cur,
                us,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
    }

    pub fn snapshot(&self) -> PipelineMetricsSnapshot {
        PipelineMetricsSnapshot {
            capture_frames: self.capture_frames.load(Ordering::Relaxed),
            encode_frames: self.encode_frames.load(Ordering::Relaxed),
            encode_idr_frames: self.encode_idr_frames.load(Ordering::Relaxed),
            encode_drops: self.encode_drops.load(Ordering::Relaxed),
            encode_time_us_total: self.encode_time_us_total.load(Ordering::Relaxed),
            encode_time_us_max: self.encode_time_us_max.load(Ordering::Relaxed),
            tx_drop_full: self.tx_drop_full.load(Ordering::Relaxed),
            rx_drop_oversized: self.rx_drop_oversized.load(Ordering::Relaxed),
            rx_pkts: self.rx_pkts.load(Ordering::Relaxed),
            fec_ok: self.fec_ok.load(Ordering::Relaxed),
            fec_fail: self.fec_fail.load(Ordering::Relaxed),
            expired_frames: self.expired_frames.load(Ordering::Relaxed),
            decode_q_drops: self.decode_q_drops.load(Ordering::Relaxed),
            decode_errors: self.decode_errors.load(Ordering::Relaxed),
            idr_req_sent: self.idr_req_sent.load(Ordering::Relaxed),
            idr_req_dropped: self.idr_req_dropped.load(Ordering::Relaxed),
            present_frames: self.present_frames.load(Ordering::Relaxed),
            present_drops: self.present_drops.load(Ordering::Relaxed),
            ctrl_enqueue_drops: self.ctrl_enqueue_drops.load(Ordering::Relaxed),
            audio_underruns: self.audio_underruns.load(Ordering::Relaxed),
            audio_xrun_trims: self.audio_xrun_trims.load(Ordering::Relaxed),
            audio_decrypt_failures: self.audio_decrypt_failures.load(Ordering::Relaxed),
            mic_drops: self.mic_drops.load(Ordering::Relaxed),
            last_video_err: self.last_video_err.load(Ordering::Relaxed),
            last_audio_err: self.last_audio_err.load(Ordering::Relaxed),
            last_udp_errno: self.last_udp_errno.load(Ordering::Relaxed),
            last_codec_resets: self.last_codec_resets.load(Ordering::Relaxed),
            last_aaudio_rc: self.last_aaudio_rc.load(Ordering::Relaxed),
        }
    }

    pub fn reset(&self) {
        self.capture_frames.store(0, Ordering::Relaxed);
        self.encode_frames.store(0, Ordering::Relaxed);
        self.encode_idr_frames.store(0, Ordering::Relaxed);
        self.encode_drops.store(0, Ordering::Relaxed);
        self.encode_time_us_total.store(0, Ordering::Relaxed);
        self.encode_time_us_max.store(0, Ordering::Relaxed);
        self.tx_drop_full.store(0, Ordering::Relaxed);
        self.rx_drop_oversized.store(0, Ordering::Relaxed);
        self.rx_pkts.store(0, Ordering::Relaxed);
        self.fec_ok.store(0, Ordering::Relaxed);
        self.fec_fail.store(0, Ordering::Relaxed);
        self.expired_frames.store(0, Ordering::Relaxed);
        self.decode_q_drops.store(0, Ordering::Relaxed);
        self.decode_errors.store(0, Ordering::Relaxed);
        self.idr_req_sent.store(0, Ordering::Relaxed);
        self.idr_req_dropped.store(0, Ordering::Relaxed);
        self.present_frames.store(0, Ordering::Relaxed);
        self.present_drops.store(0, Ordering::Relaxed);
        self.ctrl_enqueue_drops.store(0, Ordering::Relaxed);
        self.audio_underruns.store(0, Ordering::Relaxed);
        self.audio_xrun_trims.store(0, Ordering::Relaxed);
        self.audio_decrypt_failures.store(0, Ordering::Relaxed);
        self.mic_drops.store(0, Ordering::Relaxed);
        self.last_video_err.store(0, Ordering::Relaxed);
        self.last_audio_err.store(0, Ordering::Relaxed);
        self.last_udp_errno.store(0, Ordering::Relaxed);
        self.last_codec_resets.store(0, Ordering::Relaxed);
        self.last_aaudio_rc.store(0, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PipelineMetricsSnapshot {
    pub capture_frames: u64,
    pub encode_frames: u64,
    pub encode_idr_frames: u64,
    pub encode_drops: u64,
    pub encode_time_us_total: u64,
    pub encode_time_us_max: u64,
    pub tx_drop_full: u64,
    pub rx_drop_oversized: u64,
    pub rx_pkts: u64,
    pub fec_ok: u64,
    pub fec_fail: u64,
    pub expired_frames: u64,
    pub decode_q_drops: u64,
    pub decode_errors: u64,
    pub idr_req_sent: u64,
    pub idr_req_dropped: u64,
    pub present_frames: u64,
    pub present_drops: u64,
    pub ctrl_enqueue_drops: u64,
    pub audio_underruns: u64,
    pub audio_xrun_trims: u64,
    pub audio_decrypt_failures: u64,
    pub mic_drops: u64,
    pub last_video_err: i32,
    pub last_audio_err: i32,
    pub last_udp_errno: i32,
    pub last_codec_resets: u64,
    pub last_aaudio_rc: i32,
}

pub const SPAN_FLAG_HOST: u16 = 1 << 0;
pub const SPAN_FLAG_IDR: u16 = 1 << 1;
pub const SPAN_FLAG_ANOMALOUS: u16 = 1 << 2;
pub const SPAN_FLAG_FEC_FAILED: u16 = 1 << 3;
pub const SPAN_FLAG_DECODE_SLOW: u16 = 1 << 4;
pub const SPAN_FLAG_DROP: u16 = 1 << 5;

/// Fixed 64-byte binary frame lifecycle record for zero-alloc RT tracing.
///
/// Host meaning:
///   - `t0_mono_us`: capture_mono_us
///   - `t1_mono_us`: encode_done_mono_us
///   - `t2_mono_us`: tx_done_mono_us
///   - `t3_mono_us`: unused (0)
///   - `t4_mono_us`: unused (0)
///   - `bytes_or_pkts`: encoded bytes
///   - `aux`: qp
///
/// Client meaning:
///   - `t0_mono_us`: first_pkt_mono_us
///   - `t1_mono_us`: last_pkt_mono_us
///   - `t2_mono_us`: fec_done_mono_us
///   - `t3_mono_us`: decode_submit_mono_us
///   - `t4_mono_us`: present_mono_us
///   - `bytes_or_pkts`: (pkts_data << 16) | pkts_fec_used
///   - `aux`: host_latency_100us
#[repr(C, align(64))]
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct FrameSpan {
    pub t0_mono_us: u64,
    pub t1_mono_us: u64,
    pub t2_mono_us: u64,
    pub t3_mono_us: u64,
    pub t4_mono_us: u64,
    pub session_id_short: u32,
    pub frame_id: u32,
    pub bytes_or_pkts: u32,
    pub aux: u32,
    pub flags: u16,
    pub _pad: [u8; 6],
}

const _: () = assert!(std::mem::size_of::<FrameSpan>() == 64);

impl FrameSpan {
    #[inline]
    pub fn should_record(frame_id: u32, is_idr: bool, is_anomalous: bool) -> bool {
        is_idr || is_anomalous || (frame_id % 60 == 0)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub const fn host(
        session_id_short: u32,
        frame_id: u32,
        capture_mono_us: u64,
        encode_done_mono_us: u64,
        tx_done_mono_us: u64,
        bytes: u32,
        is_idr: bool,
        qp: u32,
        extra_flags: u16,
    ) -> Self {
        let mut flags = SPAN_FLAG_HOST | extra_flags;
        if is_idr {
            flags |= SPAN_FLAG_IDR;
        }
        Self {
            t0_mono_us: capture_mono_us,
            t1_mono_us: encode_done_mono_us,
            t2_mono_us: tx_done_mono_us,
            t3_mono_us: 0,
            t4_mono_us: 0,
            session_id_short,
            frame_id,
            bytes_or_pkts: bytes,
            aux: qp,
            flags,
            _pad: [0; 6],
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub const fn client(
        session_id_short: u32,
        frame_id: u32,
        first_pkt_mono_us: u64,
        last_pkt_mono_us: u64,
        fec_done_mono_us: u64,
        decode_submit_mono_us: u64,
        present_mono_us: u64,
        host_latency_100us: u32,
        pkts_data: u16,
        pkts_fec_used: u16,
        extra_flags: u16,
    ) -> Self {
        Self {
            t0_mono_us: first_pkt_mono_us,
            t1_mono_us: last_pkt_mono_us,
            t2_mono_us: fec_done_mono_us,
            t3_mono_us: decode_submit_mono_us,
            t4_mono_us: present_mono_us,
            session_id_short,
            frame_id,
            bytes_or_pkts: ((pkts_data as u32) << 16) | (pkts_fec_used as u32),
            aux: host_latency_100us,
            flags: extra_flags,
            _pad: [0; 6],
        }
    }
}

impl FrameSpan {
    #[inline]
    fn to_words(self) -> [u64; 8] {
        [
            self.t0_mono_us,
            self.t1_mono_us,
            self.t2_mono_us,
            self.t3_mono_us,
            self.t4_mono_us,
            (self.session_id_short as u64) | ((self.frame_id as u64) << 32),
            (self.bytes_or_pkts as u64) | ((self.aux as u64) << 32),
            self.flags as u64,
        ]
    }

    #[inline]
    fn from_words(w: [u64; 8]) -> Self {
        Self {
            t0_mono_us: w[0],
            t1_mono_us: w[1],
            t2_mono_us: w[2],
            t3_mono_us: w[3],
            t4_mono_us: w[4],
            session_id_short: w[5] as u32,
            frame_id: (w[5] >> 32) as u32,
            bytes_or_pkts: w[6] as u32,
            aux: (w[6] >> 32) as u32,
            flags: w[7] as u16,
            _pad: [0; 6],
        }
    }
}

/// Slot protected by an odd/even sequence lock with atomic payload words so
/// concurrent readers and writers never exhibit a data race or observe torn spans.
struct SeqSlot {
    seq: AtomicU64,
    words: [AtomicU64; 8],
}

impl SeqSlot {
    const fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            words: [const { AtomicU64::new(0) }; 8],
        }
    }

    #[inline]
    fn try_write(&self, value: FrameSpan) -> bool {
        let cur = self.seq.load(Ordering::Relaxed);
        if cur & 1 != 0 {
            return false; // Writer already holds slot; never spin on RT thread.
        }
        if self
            .seq
            .compare_exchange(cur, cur + 1, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return false;
        }
        let words = value.to_words();
        for (dst, src) in self.words.iter().zip(words.iter()) {
            dst.store(*src, Ordering::Relaxed);
        }
        self.seq.store(cur + 2, Ordering::Release);
        true
    }

    #[inline]
    fn read_consistent(&self) -> Option<FrameSpan> {
        for _ in 0..4 {
            let s1 = self.seq.load(Ordering::Acquire);
            if s1 == 0 || (s1 & 1) != 0 {
                continue;
            }
            let mut words = [0u64; 8];
            for (dst, src) in words.iter_mut().zip(self.words.iter()) {
                *dst = src.load(Ordering::Relaxed);
            }
            std::sync::atomic::fence(Ordering::Acquire);
            let s2 = self.seq.load(Ordering::Relaxed);
            if s1 == s2 {
                return Some(FrameSpan::from_words(words));
            }
        }
        None
    }
}

/// Fixed-size lock-free ring buffer of 64-byte [`FrameSpan`] records.
pub struct FrameSpanRing<const N: usize = 256> {
    write_idx: AtomicU64,
    dropped: AtomicU64,
    slots: [SeqSlot; N],
}

impl<const N: usize> FrameSpanRing<N> {
    pub const fn new() -> Self {
        assert!(N > 0 && N.is_power_of_two(), "FrameSpanRing N must be a power of two");
        Self {
            write_idx: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            slots: [const { SeqSlot::new() }; N],
        }
    }

    /// Record a span without blocking or allocating.
    #[inline]
    pub fn record(&self, span: FrameSpan) {
        let idx = (self.write_idx.fetch_add(1, Ordering::Relaxed) as usize) & (N - 1);
        if !self.slots[idx].try_write(span) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn dropped_count(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Snapshot the most recent valid spans (oldest-first approximation).
    pub fn snapshot_recent(&self, limit: usize) -> Vec<FrameSpan> {
        let head = self.write_idx.load(Ordering::Relaxed);
        let count = head.min(N as u64).min(limit as u64) as usize;
        let mut out = Vec::with_capacity(count);
        let start = head.saturating_sub(count as u64);
        for offset in 0..count {
            let idx = ((start + offset as u64) as usize) & (N - 1);
            if let Some(span) = self.slots[idx].read_consistent() {
                out.push(span);
            }
        }
        out
    }
}

impl<const N: usize> Default for FrameSpanRing<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_span_is_exactly_64_bytes() {
        assert_eq!(std::mem::size_of::<FrameSpan>(), 64);
        assert_eq!(std::mem::align_of::<FrameSpan>(), 64);
        assert_eq!(std::mem::align_of::<PipelineMetrics>(), 64);
    }

    #[test]
    fn ring_records_and_wraps() {
        let ring: FrameSpanRing<8> = FrameSpanRing::new();
        for i in 0..12u32 {
            ring.record(FrameSpan::host(1, i, i as u64 * 10, i as u64 * 11, i as u64 * 12, 1000, i == 0, 22, 0));
        }
        let recent = ring.snapshot_recent(8);
        assert_eq!(recent.len(), 8);
        assert_eq!(recent.first().unwrap().frame_id, 4);
        assert_eq!(recent.last().unwrap().frame_id, 11);
    }

    #[test]
    fn metrics_max_and_counters() {
        let m = PipelineMetrics::new();
        m.record_encode_time_us(1200);
        m.record_encode_time_us(500);
        m.record_encode_time_us(3400);
        let snap = m.snapshot();
        assert_eq!(snap.encode_time_us_total, 5100);
        assert_eq!(snap.encode_time_us_max, 3400);
    }

    #[test]
    fn ring_concurrent_read_write_stress_never_tears() {
        use std::sync::atomic::AtomicBool;
        use std::sync::Arc;
        use std::thread;

        let ring = Arc::new(FrameSpanRing::<32>::new());
        let done = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();

        for writer_id in 1u32..=4 {
            let ring = Arc::clone(&ring);
            handles.push(thread::spawn(move || {
                for seq in 0u32..5_000 {
                    let base = ((writer_id as u64) << 32) | (seq as u64);
                    let span = FrameSpan::client(
                        writer_id,
                        seq,
                        base,
                        base.wrapping_add(1),
                        base.wrapping_add(2),
                        base.wrapping_add(3),
                        base.wrapping_add(4),
                        seq ^ 0xA5A5,
                        writer_id as u16,
                        (seq & 0xFFFF) as u16,
                        (writer_id as u16) | SPAN_FLAG_IDR,
                    );
                    ring.record(span);
                }
            }));
        }

        let mut reader_handles = Vec::new();
        for _ in 0..2 {
            let ring = Arc::clone(&ring);
            let done = Arc::clone(&done);
            reader_handles.push(thread::spawn(move || {
                let mut observed = 0usize;
                while !done.load(Ordering::Acquire) {
                    for s in ring.snapshot_recent(32) {
                        let expected_base = ((s.session_id_short as u64) << 32) | (s.frame_id as u64);
                        assert_eq!(s.t0_mono_us, expected_base);
                        assert_eq!(s.t1_mono_us, expected_base.wrapping_add(1));
                        assert_eq!(s.t2_mono_us, expected_base.wrapping_add(2));
                        assert_eq!(s.t3_mono_us, expected_base.wrapping_add(3));
                        assert_eq!(s.t4_mono_us, expected_base.wrapping_add(4));
                        assert_eq!(s.aux, s.frame_id ^ 0xA5A5);
                        assert_eq!(
                            s.bytes_or_pkts,
                            ((s.session_id_short as u32) << 16) | (s.frame_id & 0xFFFF)
                        );
                        assert_eq!(s.flags, (s.session_id_short as u16) | SPAN_FLAG_IDR);
                        observed += 1;
                    }
                }
                observed
            }));
        }

        for h in handles {
            h.join().unwrap();
        }
        done.store(true, Ordering::Release);
        let total_observed: usize = reader_handles.into_iter().map(|h| h.join().unwrap()).sum();
        assert!(total_observed > 0);
        assert!(!ring.snapshot_recent(32).is_empty());
    }
}
