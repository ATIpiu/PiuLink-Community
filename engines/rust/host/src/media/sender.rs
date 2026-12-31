use super::Mode;
use crate::{
    encoded_frame::EncodedFrame,
    video_cipher::VideoCipher,
    video_header::pl_write_header,
    video_sender::{pl_video_shard, pl_video_source},
};
use anyhow::{ensure, Context, Result};
use std::{
    net::{SocketAddr, UdpSocket},
    sync::{atomic::Ordering, mpsc, Arc},
    thread,
    time::{Duration, Instant},
};

pub(super) struct Sender {
    pub(super) source: std::net::IpAddr,
    pub(super) timer: crate::network_send::Timer,
    pub(super) next_frame_start: Instant,
    pub(super) epoch: Instant,
    pub(super) last_presentation: Instant,
    pub(super) seq: u32,
    pub(super) frame: u32,
    pub(super) cipher: VideoCipher,
    pub(super) slab: Vec<u8>,
    pub(super) uso_supported: Option<bool>,
}

pub(super) fn copy_video_payload(
    destination: &mut [u8],
    offset: usize,
    header: &[u8; 8],
    au: &[u8],
) {
    // The short header and the access unit form one logical byte stream.
    let header_tail = header.get(offset..).unwrap_or_default();
    let header_len = header_tail.len().min(destination.len());
    let (prefix, payload) = destination.split_at_mut(header_len);
    prefix.copy_from_slice(&header_tail[..header_len]);

    let start = (offset + header_len).saturating_sub(header.len());
    let end = (start + payload.len()).min(au.len());
    let copied = end - start;
    payload[..copied].copy_from_slice(&au[start..end]);
    payload[copied..].fill(0);
}

impl Sender {
    pub(super) fn send(
        &mut self,
        sock: &UdpSocket,
        to: SocketAddr,
        frame: &EncodedFrame,
        captured: Option<Instant>,
        m: Mode,
    ) -> Result<()> {
        let au = &frame.data;
        // A keyframe begins a fresh independently-decodable GOP; do not advance
        // the wire frame number by locally-discarded pre-IDR frames, otherwise
        // receivers report local capture-queue drops as massive network loss.
        if !frame.key {
            self.frame = self
                .frame
                .checked_add(frame.skipped_before)
                .context("frame counter exhausted")?;
        }
        let capacity = m.packet - 16;
        let mut header = [0; 8];
        let idr = frame.key;
        ensure!(
            pl_write_header(
                &mut header,
                au.len(),
                capacity as u32,
                idr,
                frame.recovered,
                captured.map_or(0, |t| t.elapsed().as_micros().min(i64::MAX as u128) as i64)
            ),
            "invalid header"
        );
        let frame_len = header.len() + au.len();
        let packets = frame_len.div_ceil(capacity);
        let effective_fec = if idr && m.idr_storm_pacing {
            m.fec_percentage.min(10)
        } else {
            m.fec_percentage
        };
        let layout = crate::video_fec::FrameLayout::new(
            frame_len + 32 * packets,
            capacity + 32,
            effective_fec,
        )
        .ok_or_else(|| {
            anyhow::Error::new(OversizedEncodedFrame(format!(
                "{frame_len} bytes / {packets} packets"
            )))
        })?;
        let blocks = layout.blocks;
        let presented = captured
            .unwrap_or(self.next_frame_start)
            .max(self.last_presentation);
        self.last_presentation = presented;
        let elapsed = presented.duration_since(self.epoch).as_nanos();
        let pts = ((elapsed * 90_000 + 500_000_000) / 1_000_000_000) as u32;
        let start = Instant::now().max(self.next_frame_start);
        let block_capacity = layout.source_per_block * capacity;
        let block_starts = (0..frame_len).step_by(block_capacity);
        let source_count = |offset: usize| {
            (frame_len - offset).min(block_capacity).div_ceil(capacity) as u32
        };
        let total_shards = block_starts
            .clone()
            .map(source_count)
            .map(|count| count + layout.repair(count, m.min_fec).0)
            .sum();
        // The legacy pacing limits the sender to a fast LAN. Subdivide each
        // batch so a slower negotiated link doesn't receive a 64 KiB burst, and
        // smooth WAN keyframes to avoid tripping ISP UDP token-bucket policers.
        let link = crate::network_send::LinkPacing::for_frame(
            capacity + 64 + 28,
            total_shards,
            m.link_kbps,
            m.fps,
            idr,
            m.idr_storm_pacing,
        );
        let mut link_due = start;
        let mut pacing = crate::video_sender::Pacing::default();
        ensure!(
            crate::video_sender::pl_pacing_init(&mut pacing, capacity + 32),
            "invalid video shard size"
        );
        let stride = 64 + capacity;
        for (b, offset) in block_starts.enumerate() {
            let count = source_count(offset);
            let (parity, percent) = layout.repair(count, m.min_fec);
            let total = (count + parity) as usize;
            let needed = total * stride;
            if self.slab.len() < needed {
                self.slab.resize(needed, 0);
            }
            for i in 0..count as usize {
                let packet = &mut self.slab[i * stride..(i + 1) * stride];
                packet[32..64].fill(0);
                pl_video_source(
                    (&mut packet[32..64]).try_into()?,
                    self.seq,
                    i as u32,
                    count,
                    self.frame,
                    b as u8,
                    (blocks - 1) as u8,
                );
                copy_video_payload(&mut packet[64..], offset + i * capacity, &header, au);
            }
            if parity != 0 {
                ensure!(
                    total <= 255,
                    "video FEC shard count {total} exceeds 255-shard buffer limit"
                );
                let mut buffers = [std::ptr::null_mut(); 255];
                let base = self.slab.as_mut_ptr();
                for (i, slot) in buffers[..total].iter_mut().enumerate() {
                    *slot = unsafe { base.add(i * stride + 32) };
                }
                // Each pointer covers a distinct initialized header and payload.
                ensure!(
                    unsafe {
                        crate::recovery::pl_video_encode(
                            buffers.as_ptr(),
                            count,
                            parity,
                            (32 + capacity) as u32,
                        )
                    } == 0,
                    "encoding video repair shards"
                );
            }
            for i in 0..total {
                let packet = &mut self.slab[i * stride..(i + 1) * stride];
                pl_video_shard(
                    (&mut packet[32..64]).try_into()?,
                    self.seq,
                    i as u32,
                    pts,
                    self.frame,
                    count,
                    percent,
                    b as u8,
                    (blocks - 1) as u8,
                );
                let (prefix, ciphertext) = packet.split_at_mut(32);
                ensure!(
                    self.cipher.seal(self.frame, prefix.try_into()?, ciphertext),
                    "video seal failed"
                );
            }
            let uniform_lengths = [stride; 64];
            let mut first = 0;
            for end in 1..=total {
                let mut offset = -1;
                if crate::video_sender::pl_pacing_due(
                    &mut pacing,
                    (end - first) as u32,
                    end == total,
                    &mut offset,
                ) {
                    if offset >= 0 {
                        self.timer
                            .wait_until(start + Duration::from_nanos(offset as u64))?;
                    }
                    let mut batch_start = first;
                    while batch_start < end {
                        let batch_len = (end - batch_start).min(link.batch_size).min(64);
                        self.timer.wait_until(link_due)?;
                        let dispatched = Instant::now();
                        crate::network_send::send_slab(
                            sock,
                            self.source,
                            to,
                            &self.slab[batch_start * stride..(batch_start + batch_len) * stride],
                            stride,
                            &uniform_lengths[..batch_len],
                            &mut self.uso_supported,
                        )?;
                        // Preserve the timeline on short timer overshoots. Limit
                        // catch-up after a long FEC computation to one millisecond.
                        link_due = link_due.max(dispatched - Duration::from_millis(1))
                            + link.interval * batch_len as u32;
                        batch_start += batch_len;
                    }
                    first = end;
                }
            }
            self.seq = self.seq.wrapping_add(count + parity);
        }
        self.next_frame_start = link_due
            .max(start + Duration::from_nanos(crate::video_sender::pl_pacing_end(&pacing) as u64));
        if self.frame == 1 {
            eprintln!(
                "Sent desktop frame 1: {}x{} {}, {packets} data packets, protected={}",
                m.width,
                m.height,
                m.codec.format(),
                layout.percent != 0
            );
        }
        self.frame = self
            .frame
            .checked_add(1)
            .context("frame counter exhausted")?;
        Ok(())
    }
}

struct VideoTxJob {
    completion: Option<mpsc::Sender<()>>,
    to: SocketAddr,
    frame: EncodedFrame,
    captured: Option<Instant>,
    mode: Mode,
}

pub(super) struct VideoTx {
    tx: Option<mpsc::SyncSender<VideoTxJob>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    error: Arc<std::sync::Mutex<Option<String>>>,
    pub(super) frame: u32,
    worker: Option<thread::JoinHandle<()>>,
}

#[derive(Debug)]
struct OversizedEncodedFrame(String);

impl std::fmt::Display for OversizedEncodedFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "encoded frame exceeds GameStream limit: {}", self.0)
    }
}

impl std::error::Error for OversizedEncodedFrame {}

impl VideoTx {
    pub(super) fn spawn(mut sender: Sender, sock: UdpSocket) -> Result<Self> {
        let initial_frame = sender.frame;
        // Keep the transmit queue tight (1 frame) so transient pacing slowdowns
        // never accumulate 4+ frames of silent FIFO latency ahead of the wire.
        let (tx, rx) = mpsc::sync_channel::<VideoTxJob>(1);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let error = Arc::new(std::sync::Mutex::new(None));
        let worker_error = Arc::clone(&error);
        let worker = thread::Builder::new()
            .name("piulink-video-tx".into())
            .spawn(move || {
                #[cfg(windows)]
                unsafe {
                    let _ = windows_sys::Win32::System::Threading::SetThreadPriority(
                        windows_sys::Win32::System::Threading::GetCurrentThread(),
                        windows_sys::Win32::System::Threading::THREAD_PRIORITY_HIGHEST,
                    );
                }
                while !worker_stop.load(Ordering::Acquire) {
                    let Ok(job) = rx.recv() else { break };
                    if worker_stop.load(Ordering::Acquire) {
                        break;
                    }
                    if let Err(err) = sender.send(&sock, job.to, &job.frame, job.captured, job.mode) {
                        if err.downcast_ref::<OversizedEncodedFrame>().is_some() {
                            eprintln!("Video: dropping oversized encoded frame instead of aborting session: {err:#}");
                            if let Some(completion) = job.completion {
                                let _ = completion.send(());
                            }
                            continue;
                        }
                        let msg = format!("{err:#}");
                        if let Ok(mut slot) = worker_error.lock() {
                            if slot.is_none() {
                                *slot = Some(msg);
                            }
                        }
                        break;
                    }
                    if let Some(completion) = job.completion {
                        let _ = completion.send(());
                    }
                }
            })
            .context("spawning video transmit worker")?;
        Ok(Self {
            tx: Some(tx),
            stop,
            error,
            frame: initial_frame,
            worker: Some(worker),
        })
    }

    pub(super) fn next_wire_frame(&self, frame: &EncodedFrame) -> Result<u32> {
        let skipped = if frame.key { 0 } else { frame.skipped_before };
        self.frame
            .checked_add(skipped)
            .and_then(|v| v.checked_add(1))
            .context("frame counter exhausted")
    }

    pub(super) fn enqueue(
        &mut self,
        to: SocketAddr,
        frame: EncodedFrame,
        captured: Option<Instant>,
        mode: Mode,
        confirm_send: bool,
    ) -> Result<()> {
        if let Ok(slot) = self.error.lock() {
            if let Some(err) = slot.as_deref() {
                anyhow::bail!("video transmit worker failed: {err}");
            }
        }
        let next = self.next_wire_frame(&frame)?;
        let tx = self.tx.as_ref().context("video transmit worker closed")?;
        let (completion, receipt) = if confirm_send {
            let (tx, rx) = mpsc::channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        if tx.send(VideoTxJob { to, frame, captured, mode, completion }).is_err() {
            if let Ok(slot) = self.error.lock() {
                if let Some(err) = slot.as_deref() {
                    anyhow::bail!("video transmit worker failed: {err}");
                }
            }
            anyhow::bail!("video transmit worker exited");
        }
        if let Some(receipt) = receipt {
            receipt.recv().context("video transmit worker did not send the frame")?;
        }
        self.frame = next;
        Ok(())
    }

    pub(super) fn try_enqueue(
        &mut self,
        to: SocketAddr,
        frame: EncodedFrame,
        captured: Option<Instant>,
        mode: Mode,
    ) -> Result<Option<EncodedFrame>> {
        if let Ok(slot) = self.error.lock() {
            if let Some(err) = slot.as_deref() {
                anyhow::bail!("video transmit worker failed: {err}");
            }
        }
        let next = self.next_wire_frame(&frame)?;
        let tx = self.tx.as_ref().context("video transmit worker closed")?;
        match tx.try_send(VideoTxJob {
            to,
            frame,
            captured,
            mode,
            completion: None,
        }) {
            Ok(()) => {
                self.frame = next;
                Ok(None)
            }
            Err(mpsc::TrySendError::Full(job)) => Ok(Some(job.frame)),
            Err(mpsc::TrySendError::Disconnected(_)) => {
                if let Ok(slot) = self.error.lock() {
                    if let Some(err) = slot.as_deref() {
                        anyhow::bail!("video transmit worker failed: {err}");
                    }
                }
                anyhow::bail!("video transmit worker exited");
            }
        }
    }
}

impl Drop for VideoTx {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_enqueue_returns_frame_without_blocking_when_channel_is_full() {
        let (tx, _rx) = mpsc::sync_channel::<VideoTxJob>(4);
        let mut video_tx = VideoTx {
            tx: Some(tx),
            stop: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            error: Arc::new(std::sync::Mutex::new(None)),
            frame: 1,
            worker: None,
        };
        let to: SocketAddr = "127.0.0.1:47998".parse().unwrap();
        let mode = Mode {
            control_v13: true,
            adaptive: false,
            codec: crate::codec::Codec::Hevc,
            encoder: crate::encoder_policy::Backend::Nvenc,
            encoder_options: Default::default(),
            width: 1920,
            height: 1080,
            fps: 120,
            rate: crate::frame_rate::FrameRate::negotiated(120, 120),
            packet: 1024,
            min_fec: 2,
            fec_percentage: 20,
            reference_limit: 0,
            csc: 0,
            main10: false,
            chroma444: false,
            bitrate_kbps: 75_000,
            link_kbps: 75_000,
            audio_ms: 5,
            audio_bps: 192_000,
            audio_layout: crate::stream_budget::AudioLayout::standard(2, false).unwrap().0,
            video_qos: false,
            audio_qos: false,
            idr_storm_pacing: false,
        };
        let make_frame = |index: u64| EncodedFrame {
            data: vec![0, 0, 0, 1, 0x41],
            pts: Some(Duration::from_millis(index)),
            key: false,
            recovered: false,
            native_index: Some(index),
            skipped_before: 0,
            rate_ack: None,
            target_update: None,
        };
        for i in 1..=4 {
            assert!(video_tx.try_enqueue(to, make_frame(i), None, mode).unwrap().is_none());
        }
        assert_eq!(video_tx.frame, 5);
        let returned = video_tx
            .try_enqueue(to, make_frame(5), None, mode)
            .unwrap()
            .expect("5th enqueue should return frame immediately instead of blocking");
        assert_eq!(returned.native_index, Some(5));
        assert_eq!(video_tx.frame, 5);
    }
}
