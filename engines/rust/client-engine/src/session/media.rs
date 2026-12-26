use std::{
    collections::VecDeque,
    io,
    net::UdpSocket,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    audio::AudioReceiver,
    live_bitrate::VideoRateSample,
    platform,
    receive::{
        split_for_mediacodec, AccessUnit, ReceiveEvent, VideoReceiver, FRAME_TYPE_IDR,
        FRAME_TYPE_PFRAME,
    },
};

use super::{
    state::{
        monotonic_millis, wait_until_started, CommandSender, SharedTelemetry, StartState,
        VideoFrameProgress,
    },
    SessionCommand,
};

pub(super) fn send_media_ping(sock: &UdpSocket, ping: Option<&[u8; 16]>, seq: &mut u32) {
    *seq = seq.wrapping_add(1);
    if let Some(token) = ping {
        let mut pkt = [0u8; 20];
        pkt[..16].copy_from_slice(token);
        pkt[16..].copy_from_slice(&seq.to_be_bytes());
        let _ = sock.send(&pkt);
    } else {
        let _ = sock.send(b"PING");
    }
}

pub(super) const DECODE_QUEUE_CAPACITY: usize = 8;
const VIDEO_BURST_MAX_DATAGRAMS: usize = 2048;
const DECODE_IDR_COOLDOWN: Duration = Duration::from_millis(120);
const POST_FIRST_FRAME_IDR_FIRST: Duration = Duration::from_secs(5);
const POST_FIRST_FRAME_IDR_SECOND: Duration = Duration::from_secs(10);
const POST_FIRST_FRAME_STALL_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub(super) struct VideoRxStats {
    pub(super) rx_pkts: u64,
    pub(super) expired_frames: u64,
    pub(super) decode_q_drops: u64,
    pub(super) idr_req_queued: u64,
    pub(super) idr_req_dropped: u64,
    pub(super) udp_recv_errs: u64,
    pub(super) last_udp_errno: Option<i32>,
    last_idr_sent: u64,
    last_idr_failed: u64,
    last_consumer_drops: u64,
    last_logged_at: Instant,
}

impl VideoRxStats {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            rx_pkts: 0,
            expired_frames: 0,
            decode_q_drops: 0,
            idr_req_queued: 0,
            idr_req_dropped: 0,
            udp_recv_errs: 0,
            last_udp_errno: None,
            last_idr_sent: 0,
            last_idr_failed: 0,
            last_consumer_drops: 0,
            last_logged_at: now,
        }
    }

    fn has_anomaly(&self, consumer_drops: u64, idr_failed: u64) -> bool {
        self.expired_frames > 0
            || self.decode_q_drops > 0
            || consumer_drops > 0
            || self.idr_req_queued > 0
            || self.idr_req_dropped > 0
            || idr_failed > 0
            || self.udp_recv_errs > 0
    }

    fn maybe_log_1hz(&mut self, now: Instant, telemetry: &SharedTelemetry) {
        if now.saturating_duration_since(self.last_logged_at) < Duration::from_secs(1) {
            return;
        }
        let total_idr_sent = telemetry.idr_req_sent.load(Ordering::Relaxed);
        let total_idr_failed = telemetry.idr_req_failed.load(Ordering::Relaxed);
        let total_consumer_drops = telemetry.decode_q_consumer_drops.load(Ordering::Relaxed);
        let idr_sent = total_idr_sent.saturating_sub(self.last_idr_sent);
        let idr_failed = total_idr_failed.saturating_sub(self.last_idr_failed);
        let consumer_drops = total_consumer_drops.saturating_sub(self.last_consumer_drops);
        self.last_idr_sent = total_idr_sent;
        self.last_idr_failed = total_idr_failed;
        self.last_consumer_drops = total_consumer_drops;
        if self.has_anomaly(consumer_drops, idr_failed) {
            eprintln!(
                "pl-client-engine: video-rx 1s rx_pkts={} expired={} dec_q_drops={} dec_c_drops={} idr_queued={} idr_sent={} idr_failed={} idr_dropped={} udp_errs={} last_errno={:?}",
                self.rx_pkts,
                self.expired_frames,
                self.decode_q_drops,
                consumer_drops,
                self.idr_req_queued,
                idr_sent,
                idr_failed,
                self.idr_req_dropped,
                self.udp_recv_errs,
                self.last_udp_errno,
            );
        }
        self.rx_pkts = 0;
        self.expired_frames = 0;
        self.decode_q_drops = 0;
        self.idr_req_queued = 0;
        self.idr_req_dropped = 0;
        self.udp_recv_errs = 0;
        self.last_udp_errno = None;
        self.last_logged_at = now;
    }
}

fn enqueue_idr(cmd_tx: &CommandSender, stats: &mut VideoRxStats) {
    if cmd_tx.enqueue(SessionCommand::RequestIdr, true).is_ok() {
        stats.idr_req_queued += 1;
    } else {
        stats.idr_req_dropped += 1;
    }
}

fn consume_decode_needs_idr(
    decode_needs_idr: &AtomicBool,
    needs_idr: &mut bool,
    receiver: &mut VideoReceiver,
    cmd_tx: &CommandSender,
    last_idr_req: &mut Instant,
    now: Instant,
    stats: &mut VideoRxStats,
) -> bool {
    if !decode_needs_idr.swap(false, Ordering::AcqRel) {
        return false;
    }
    *needs_idr = true;
    receiver.require_keyframe();
    if now.saturating_duration_since(*last_idr_req) >= DECODE_IDR_COOLDOWN {
        enqueue_idr(cmd_tx, stats);
        *last_idr_req = now;
        return true;
    }
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StallAction {
    None,
    RequestIdr,
    Terminate,
}

#[derive(Debug, Default)]
pub(super) struct VideoStallWatchdog {
    last_output_progress: Option<Instant>,
    idr_stage: u8,
}

impl VideoStallWatchdog {
    pub(super) fn poll(
        &mut self,
        first_frame_decoded: bool,
        now: Instant,
        last_output_progress: Instant,
    ) -> StallAction {
        if !first_frame_decoded {
            self.last_output_progress = None;
            self.idr_stage = 0;
            return StallAction::None;
        }
        if self.last_output_progress != Some(last_output_progress) {
            self.last_output_progress = Some(last_output_progress);
            self.idr_stage = 0;
        }
        let elapsed = now.saturating_duration_since(last_output_progress);
        if elapsed >= POST_FIRST_FRAME_STALL_TIMEOUT {
            StallAction::Terminate
        } else if elapsed >= POST_FIRST_FRAME_IDR_SECOND && self.idr_stage < 2 {
            self.idr_stage = 2;
            StallAction::RequestIdr
        } else if elapsed >= POST_FIRST_FRAME_IDR_FIRST && self.idr_stage < 1 {
            self.idr_stage = 1;
            StallAction::RequestIdr
        } else {
            StallAction::None
        }
    }
}

pub(super) struct DecodeJob {
    pub(super) unit: AccessUnit,
    pub(super) recv_ms: i64,
    pub(super) epoch: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DecodePushResult {
    Enqueued,
    Superseded(u64),
    Full,
    Closed,
}

struct DecodeQueueInner {
    queue: VecDeque<DecodeJob>,
    capacity: usize,
    epoch: u64,
    closed: bool,
}

/// Unified bounded decode queue with IDR-superseding semantics.
///
/// When the queue is full and a keyframe arrives, only frames *older* than
/// that keyframe (already buffered in the queue) are dropped; any P-frames
/// enqueued *after* the keyframe stay strictly ordered behind it under the
/// same epoch.
pub(super) struct DecodeQueue {
    inner: Mutex<DecodeQueueInner>,
    not_empty: Condvar,
}

impl DecodeQueue {
    pub(super) fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            inner: Mutex::new(DecodeQueueInner {
                queue: VecDeque::with_capacity(capacity),
                capacity,
                epoch: 0,
                closed: false,
            }),
            not_empty: Condvar::new(),
        }
    }

    pub(super) fn push(&self, mut job: DecodeJob) -> DecodePushResult {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.closed {
            return DecodePushResult::Closed;
        }
        if job.unit.keyframe {
            inner.epoch = inner.epoch.wrapping_add(1);
            job.epoch = inner.epoch;
            if inner.queue.len() >= inner.capacity {
                let dropped = inner.queue.len() as u64;
                inner.queue.clear();
                inner.queue.push_back(job);
                self.not_empty.notify_one();
                return DecodePushResult::Superseded(dropped);
            }
            inner.queue.push_back(job);
            self.not_empty.notify_one();
            return DecodePushResult::Enqueued;
        }
        if inner.queue.len() >= inner.capacity {
            return DecodePushResult::Full;
        }
        job.epoch = inner.epoch;
        inner.queue.push_back(job);
        self.not_empty.notify_one();
        DecodePushResult::Enqueued
    }

    pub(super) fn pop(&self) -> Option<DecodeJob> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(job) = inner.queue.pop_front() {
                return Some(job);
            }
            if inner.closed {
                return None;
            }
            inner = self
                .not_empty
                .wait(inner)
                .unwrap_or_else(|e| e.into_inner());
        }
    }

    pub(super) fn close(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.closed = true;
        self.not_empty.notify_all();
    }

    #[cfg(test)]
    pub(super) fn try_pop(&self) -> Option<DecodeJob> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.queue.pop_front()
    }
}

fn should_decode_job(
    job: &DecodeJob,
    wait_idr: &mut bool,
    active_epoch: &mut Option<u64>,
    decode_needs_idr: &AtomicBool,
    consumer_drops: &AtomicU64,
) -> bool {
    if job.unit.keyframe {
        *wait_idr = false;
        *active_epoch = Some(job.epoch);
        true
    } else if *wait_idr || active_epoch.is_some_and(|epoch| epoch != job.epoch) {
        consumer_drops.fetch_add(1, Ordering::Relaxed);
        if !*wait_idr {
            *wait_idr = true;
            decode_needs_idr.store(true, Ordering::Release);
        }
        false
    } else {
        true
    }
}

pub(super) fn is_transient_udp_recv_error(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock
            | io::ErrorKind::TimedOut
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::Interrupted
    ) || err.raw_os_error() == Some(10054)
}

pub(super) fn drain_udp_burst(
    sock: &UdpSocket,
    dgram: &mut [u8],
    first_n: usize,
    stopped: &AtomicBool,
    mut on_datagram: impl FnMut(&mut [u8]) -> bool,
) {
    let _ = sock.set_nonblocking(true);
    let mut first = Some(first_n);
    for _ in 0..VIDEO_BURST_MAX_DATAGRAMS {
        if stopped.load(Ordering::Acquire) {
            break;
        }
        let n = match first.take() {
            Some(n) => n,
            None => match sock.recv(dgram) {
                Ok(n) if n > 0 => n,
                Ok(_) => break,
                Err(ref err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    break;
                }
                Err(ref err) if is_transient_udp_recv_error(err) => continue,
                Err(_) => break,
            },
        };
        if !on_datagram(&mut dgram[..n]) {
            break;
        }
    }
    let _ = sock.set_nonblocking(false);
    let _ = sock.set_read_timeout(Some(super::connect::MEDIA_UDP_READ_TIMEOUT));
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run_video_loop(
    sock: UdpSocket,
    ping_token: Option<[u8; 16]>,
    mut ping_seq: u32,
    receiver: &mut VideoReceiver,
    codec: crate::Codec,
    preserve_hevc_sei: bool,
    stopped: Arc<AtomicBool>,
    cmd_tx: CommandSender,
    telemetry: Arc<SharedTelemetry>,
    terminated: Arc<AtomicBool>,
    start_gate: Arc<(Mutex<StartState>, std::sync::Condvar)>,
) {
    let started = Instant::now();
    let decode_queue = Arc::new(DecodeQueue::new(DECODE_QUEUE_CAPACITY));
    let first_frame_decoded = Arc::new(AtomicBool::new(false));
    let last_decode_submit_ms = Arc::new(AtomicU64::new(0));
    let last_decode_output_ms = Arc::new(AtomicU64::new(0));

    let dec_stopped = Arc::clone(&stopped);
    let dec_queue = Arc::clone(&decode_queue);
    let dec_first_decoded = Arc::clone(&first_frame_decoded);
    let dec_last_submit_ms = Arc::clone(&last_decode_submit_ms);
    let dec_last_output_ms = Arc::clone(&last_decode_output_ms);
    let dec_telemetry = Arc::clone(&telemetry);
    let decode_thread = match thread::Builder::new()
        .name("pl-video-dec".into())
        .spawn(move || {
            let bridge = platform::bridge();
            let bridge_present = bridge.is_some();
            let Some(mut video_sink) = bridge.and_then(|b| b.open_video_sink()) else {
                eprintln!(
                    "pl-client-engine: open_video_sink returned None (bridge_present={bridge_present} codec={codec:?})"
                );
                return;
            };
            let mut prev_output_count = video_sink.decoded_frame_count();
            let mut wait_idr = false;
            let mut active_epoch: Option<u64> = None;
            while let Some(job) = dec_queue.pop() {
                if dec_stopped.load(Ordering::Acquire) {
                    break;
                }
                if !should_decode_job(
                    &job,
                    &mut wait_idr,
                    &mut active_epoch,
                    &dec_telemetry.decode_needs_idr,
                    &dec_telemetry.decode_q_consumer_drops,
                ) {
                    continue;
                }
                let enqueue_ms = monotonic_millis();
                let slices = split_for_mediacodec(
                    codec,
                    job.unit.keyframe,
                    &job.unit.bytes,
                    preserve_hevc_sei,
                );
                let ftype = if job.unit.keyframe {
                    FRAME_TYPE_IDR
                } else {
                    FRAME_TYPE_PFRAME
                };
                let mut submitted_picture = false;
                let mut failed_idr = false;
                for (utype, payload) in slices {
                    let rc = video_sink.submit_decode_unit(
                        &payload,
                        utype,
                        job.unit.number as i32,
                        ftype,
                        job.unit.host_latency_100us,
                        job.recv_ms,
                        enqueue_ms,
                    );
                    if rc != 0 {
                        eprintln!(
                            "pl-client-engine: submit_decode_unit failed codec={codec:?} frame={} is_idr={} utype={utype} rc={rc}",
                            job.unit.number,
                            job.unit.keyframe
                        );
                        failed_idr = true;
                        break;
                    }
                    submitted_picture |= utype == crate::receive::BUFFER_TYPE_PICDATA;
                }
                if failed_idr || !submitted_picture {
                    wait_idr = true;
                    dec_telemetry.decode_needs_idr.store(true, Ordering::Release);
                } else {
                    let now_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
                    dec_last_submit_ms.store(now_ms, Ordering::Release);
                    let output_advanced = match video_sink.decoded_frame_count() {
                        Some(count) => {
                            let advanced = prev_output_count.map_or(count > 0, |prev| {
                                if count < prev {
                                    count > 0
                                } else {
                                    count > prev
                                }
                            });
                            prev_output_count = Some(count);
                            advanced
                        }
                        None => true,
                    };
                    if output_advanced {
                        dec_last_output_ms.store(now_ms, Ordering::Release);
                        dec_first_decoded.store(true, Ordering::Release);
                        dec_telemetry
                            .video_frames_decoded
                            .store(job.unit.number, Ordering::Release);
                    }
                }
            }
        }) {
        Ok(t) => t,
        Err(err) => {
            eprintln!("pl-client-engine: failed to spawn pl-video-dec: {err}");
            if wait_until_started(&start_gate)
                && !stopped.load(Ordering::Acquire)
                && !terminated.swap(true, Ordering::AcqRel)
            {
                platform::cl_connection_terminated_async(-101);
            }
            return;
        }
    };

    let mut last_ping = started;
    let mut last_idr_req = started;
    let mut last_video_packet_at = started;
    let mut stall_watchdog = VideoStallWatchdog::default();
    let mut any_traffic = false;
    let mut needs_idr = true;
    let mut dgram = [0u8; 4096];
    let mut window_started = started;
    let mut window_bytes = 0u64;
    let mut progress = VideoFrameProgress::default();
    let mut window_baseline = (0_u64, 0_u64);
    let mut partial_frame_since: Option<(u32, Instant)> = None;
    let mut stats = VideoRxStats::new(started);

    while !stopped.load(Ordering::Acquire) {
        stats.maybe_log_1hz(Instant::now(), &telemetry);
        let first_decoded = first_frame_decoded.load(Ordering::Acquire);
        let dec_finished = decode_thread.is_finished();
        if dec_finished || (!first_decoded && started.elapsed() >= Duration::from_secs(12)) {
            eprintln!(
                "pl-client-engine: video startup ended elapsed_ms={} any_traffic={} dec_finished={} first_decoded={} frames_seen={} frames_decoded={} rx_pkts={} expired={} dec_q_drops={} dec_c_drops={} idr_queued={} idr_sent={} idr_failed={} idr_dropped={} udp_errs={} last_errno={:?}",
                started.elapsed().as_millis(),
                any_traffic,
                dec_finished,
                first_decoded,
                telemetry.video_frames_seen.load(Ordering::Relaxed),
                telemetry.video_frames_decoded.load(Ordering::Relaxed),
                stats.rx_pkts,
                stats.expired_frames,
                stats.decode_q_drops,
                telemetry.decode_q_consumer_drops.load(Ordering::Relaxed),
                stats.idr_req_queued,
                telemetry.idr_req_sent.load(Ordering::Relaxed),
                telemetry.idr_req_failed.load(Ordering::Relaxed),
                stats.idr_req_dropped,
                stats.udp_recv_errs,
                stats.last_udp_errno,
            );
            if wait_until_started(&start_gate)
                && !stopped.load(Ordering::Acquire)
                && !terminated.swap(true, Ordering::AcqRel)
            {
                platform::cl_connection_terminated_async(if any_traffic { -101 } else { -100 });
            }
            break;
        }
        if first_decoded {
            let now = Instant::now();
            let last_decode_output_at =
                started + Duration::from_millis(last_decode_output_ms.load(Ordering::Acquire));
            let last_decode_submit_at =
                started + Duration::from_millis(last_decode_submit_ms.load(Ordering::Acquire));
            match stall_watchdog.poll(true, now, last_decode_output_at) {
                StallAction::None => {}
                StallAction::RequestIdr => {
                    if last_idr_req.elapsed() >= Duration::from_millis(120) {
                        enqueue_idr(&cmd_tx, &mut stats);
                        last_idr_req = now;
                    }
                }
                StallAction::Terminate => {
                    eprintln!(
                        "pl-client-engine: post-first-frame video stall ({}ms since last decode output, {}ms since last decode submit, {}ms since last video packet); terminating",
                        now.saturating_duration_since(last_decode_output_at).as_millis(),
                        now.saturating_duration_since(last_decode_submit_at).as_millis(),
                        now.saturating_duration_since(last_video_packet_at).as_millis(),
                    );
                    if wait_until_started(&start_gate)
                        && !stopped.load(Ordering::Acquire)
                        && !terminated.swap(true, Ordering::AcqRel)
                    {
                        platform::cl_connection_terminated_async(-101);
                    }
                    break;
                }
            }
        }
        consume_decode_needs_idr(
            &telemetry.decode_needs_idr,
            &mut needs_idr,
            receiver,
            &cmd_tx,
            &mut last_idr_req,
            Instant::now(),
            &mut stats,
        );
        match partial_frame_since {
            Some((pending_num, since)) => {
                if receiver.pending_frame_number() != Some(pending_num) {
                    partial_frame_since = receiver
                        .pending_frame_number()
                        .map(|num| (num, Instant::now()));
                } else if since.elapsed()
                    >= Duration::from_millis(if needs_idr { 350 } else { 120 })
                {
                    if receiver.expire_pending() {
                        stats.expired_frames += 1;
                        needs_idr = true;
                        let recv_ms = monotonic_millis();
                        let mut disconnected = false;
                        let mut next_ev = receiver.pop_ready();
                        while let Some(ev) = next_ev.take() {
                            next_ev = handle_receive_event_with_stats(
                                ev,
                                receiver,
                                &mut needs_idr,
                                recv_ms,
                                &decode_queue,
                                &cmd_tx,
                                &mut last_idr_req,
                                &mut stats,
                                &mut disconnected,
                            );
                            if disconnected {
                                break;
                            }
                        }
                        if disconnected {
                            break;
                        }
                        if needs_idr && last_idr_req.elapsed() >= Duration::from_millis(120) {
                            enqueue_idr(&cmd_tx, &mut stats);
                            last_idr_req = Instant::now();
                        }
                    }
                    partial_frame_since = receiver
                        .pending_frame_number()
                        .map(|num| (num, Instant::now()));
                }
            }
            None => {
                partial_frame_since = receiver
                    .pending_frame_number()
                    .map(|num| (num, Instant::now()));
            }
        }
        if let Some(sample) = &telemetry.bitrate_sample {
            let elapsed = window_started.elapsed();
            if elapsed >= Duration::from_secs(1) {
                let assembled = progress.assembled - window_baseline.1;
                let observed = (progress.observed - window_baseline.0).max(assembled);
                if observed > 0 {
                    if let Ok(mut slot) = sample.lock() {
                        *slot = Some(VideoRateSample {
                            kbps: (window_bytes * 8 / elapsed.as_millis() as u64) as i32,
                            lost: (observed - assembled).min(i32::MAX as u64) as i32,
                            frames: observed.min(i32::MAX as u64) as i32,
                        });
                    }
                }
                window_baseline = (progress.observed, progress.assembled);
                window_started = Instant::now();
                window_bytes = 0;
            }
        }
        let ping_interval = if any_traffic {
            Duration::from_millis(500)
        } else {
            Duration::from_millis(150)
        };
        if last_ping.elapsed() >= ping_interval {
            send_media_ping(&sock, ping_token.as_ref(), &mut ping_seq);
            last_ping = Instant::now();
        }
        if needs_idr && last_idr_req.elapsed() >= Duration::from_millis(250) {
            enqueue_idr(&cmd_tx, &mut stats);
            last_idr_req = Instant::now();
        }

        match sock.recv(&mut dgram) {
            Ok(first_n) if first_n > 0 => {
                any_traffic = true;
                let mut disconnected = false;
                drain_udp_burst(&sock, &mut dgram, first_n, &stopped, |packet| {
                    let n = packet.len();
                    stats.rx_pkts += 1;
                    let recv_ms = monotonic_millis();
                    let mut counted_dgram = false;
                    let mut next_ev = Some(receiver.push(packet));
                    while let Some(ev) = next_ev.take() {
                        if !matches!(ev, ReceiveEvent::Discarded) {
                            if !counted_dgram {
                                counted_dgram = true;
                                last_video_packet_at = Instant::now();
                                window_bytes += n as u64;
                            }
                            if let Some(seen) = receiver.latest_seen_frame() {
                                if progress.update(seen, receiver.last_assembled()) {
                                    telemetry.video_frames_seen.store(seen, Ordering::Relaxed);
                                    if let Ok(mut slot) = telemetry.video_progress.lock() {
                                        *slot = Some((progress.observed, progress.assembled));
                                    }
                                }
                            }
                        }
                        consume_decode_needs_idr(
                            &telemetry.decode_needs_idr,
                            &mut needs_idr,
                            receiver,
                            &cmd_tx,
                            &mut last_idr_req,
                            Instant::now(),
                            &mut stats,
                        );
                        next_ev = handle_receive_event_with_stats(
                            ev,
                            receiver,
                            &mut needs_idr,
                            recv_ms,
                            &decode_queue,
                            &cmd_tx,
                            &mut last_idr_req,
                            &mut stats,
                            &mut disconnected,
                        );
                        if disconnected {
                            return false;
                        }
                    }
                    true
                });
                if disconnected {
                    break;
                }
            }
            Err(ref err) if is_transient_udp_recv_error(err) => continue,
            Err(ref err) => {
                stats.udp_recv_errs += 1;
                stats.last_udp_errno = err.raw_os_error();
                thread::sleep(Duration::from_millis(5));
            }
            Ok(_) => {}
        }
    }

    decode_queue.close();
    let _ = decode_thread.join();
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_receive_event(
    ev: ReceiveEvent,
    receiver: &mut VideoReceiver,
    needs_idr: &mut bool,
    recv_ms: i64,
    decode_queue: &DecodeQueue,
    cmd_tx: &CommandSender,
    last_idr_req: &mut Instant,
    _stopped: &AtomicBool,
    disconnected: &mut bool,
) -> Option<ReceiveEvent> {
    let mut stats = VideoRxStats::new(Instant::now());
    handle_receive_event_with_stats(
        ev,
        receiver,
        needs_idr,
        recv_ms,
        decode_queue,
        cmd_tx,
        last_idr_req,
        &mut stats,
        disconnected,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_receive_event_with_stats(
    ev: ReceiveEvent,
    receiver: &mut VideoReceiver,
    needs_idr: &mut bool,
    recv_ms: i64,
    decode_queue: &DecodeQueue,
    cmd_tx: &CommandSender,
    last_idr_req: &mut Instant,
    stats: &mut VideoRxStats,
    disconnected: &mut bool,
) -> Option<ReceiveEvent> {
    match ev {
        ReceiveEvent::Frame(unit) => {
            let is_keyframe = unit.keyframe;
            if is_keyframe {
                *needs_idr = false;
            }
            if *needs_idr {
                return receiver.pop_ready();
            }
            let job = DecodeJob {
                unit,
                recv_ms,
                epoch: 0,
            };
            match decode_queue.push(job) {
                DecodePushResult::Enqueued => {}
                DecodePushResult::Superseded(dropped) => {
                    stats.decode_q_drops += dropped;
                }
                DecodePushResult::Full => {
                    stats.decode_q_drops += 1;
                    *needs_idr = true;
                    receiver.require_keyframe();
                    let next_ev = receiver.pop_ready();
                    let next_is_idr =
                        matches!(&next_ev, Some(ReceiveEvent::Frame(u)) if u.keyframe);
                    if !next_is_idr && last_idr_req.elapsed() >= Duration::from_millis(120) {
                        enqueue_idr(cmd_tx, stats);
                        *last_idr_req = Instant::now();
                    }
                    return next_ev;
                }
                DecodePushResult::Closed => {
                    *disconnected = true;
                    return None;
                }
            }
            receiver.pop_ready()
        }
        ReceiveEvent::NeedKeyframe => {
            *needs_idr = true;
            let next_ev = receiver.pop_ready();
            let next_is_idr = matches!(&next_ev, Some(ReceiveEvent::Frame(u)) if u.keyframe);
            if !next_is_idr && last_idr_req.elapsed() >= Duration::from_millis(120) {
                enqueue_idr(cmd_tx, stats);
                *last_idr_req = Instant::now();
            }
            next_ev
        }
        ReceiveEvent::Pending | ReceiveEvent::Discarded => None,
    }
}

pub(super) fn run_audio_loop(
    sock: UdpSocket,
    ping_token: Option<[u8; 16]>,
    mut ping_seq: u32,
    receiver: &mut AudioReceiver,
    default_pcm_len: usize,
    stopped: Arc<AtomicBool>,
) {
    #[cfg(target_os = "android")]
    unsafe {
        // THREAD_PRIORITY_AUDIO (-16): keep audio UDP receive thread ahead of video decode / power throttling.
        if libc::setpriority(libc::PRIO_PROCESS, 0, -16) != 0 {
            let err = io::Error::last_os_error();
            eprintln!("PiuLink audio receiver: setpriority(-16) failed: {err}");
        }
    }
    #[cfg(target_os = "linux")]
    unsafe {
        // Best-effort nice boost for the audio UDP receive thread (fails silently with EPERM if unprivileged).
        let _ = libc::setpriority(libc::PRIO_PROCESS, 0, -10);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        // Thread-scoped user-interactive QoS for low-jitter audio receive without requiring root.
        let _ = libc::pthread_set_qos_class_self_np(
            libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE,
            0,
        );
    }

    let bridge = platform::bridge();
    let bridge_present = bridge.is_some();
    let Some(mut audio_sink) = bridge.and_then(|b| b.open_audio_sink(default_pcm_len)) else {
        eprintln!(
            "pl-client-engine: open_audio_sink returned None (bridge_present={bridge_present} default_pcm_len={default_pcm_len})"
        );
        return;
    };

    let mut last_ping = Instant::now();
    let mut pkt = [0u8; 2048];
    while !stopped.load(Ordering::Acquire) {
        if last_ping.elapsed() >= Duration::from_millis(500) {
            send_media_ping(&sock, ping_token.as_ref(), &mut ping_seq);
            last_ping = Instant::now();
        }
        match sock.recv(&mut pkt) {
            Ok(n) if n > 0 => {
                receiver.push(&pkt[..n], |pcm| {
                    audio_sink.play_sample(pcm);
                });
            }
            Err(ref err) if is_transient_udp_recv_error(err) => continue,
            _ => {
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        consume_decode_needs_idr, CommandSender, SessionCommand, StallAction, VideoReceiver,
        VideoRxStats, VideoStallWatchdog, DECODE_IDR_COOLDOWN, POST_FIRST_FRAME_IDR_FIRST,
        POST_FIRST_FRAME_IDR_SECOND, POST_FIRST_FRAME_STALL_TIMEOUT,
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    #[test]
    fn stall_watchdog_ignores_pre_first_frame_phase() {
        let mut wd = VideoStallWatchdog::default();
        let t0 = Instant::now();
        assert_eq!(
            wd.poll(false, t0 + Duration::from_secs(20), t0),
            StallAction::None
        );
    }

    #[test]
    fn stall_watchdog_requests_idr_twice_then_terminates() {
        let mut wd = VideoStallWatchdog::default();
        let t0 = Instant::now();

        assert_eq!(
            wd.poll(true, t0 + POST_FIRST_FRAME_IDR_FIRST - Duration::from_millis(1), t0),
            StallAction::None
        );
        assert_eq!(
            wd.poll(true, t0 + POST_FIRST_FRAME_IDR_FIRST, t0),
            StallAction::RequestIdr
        );
        // Does not repeat first-stage IDR request before second threshold.
        assert_eq!(
            wd.poll(true, t0 + POST_FIRST_FRAME_IDR_FIRST + Duration::from_secs(1), t0),
            StallAction::None
        );
        assert_eq!(
            wd.poll(true, t0 + POST_FIRST_FRAME_IDR_SECOND, t0),
            StallAction::RequestIdr
        );
        // Does not repeat second-stage IDR request before termination timeout.
        assert_eq!(
            wd.poll(true, t0 + POST_FIRST_FRAME_IDR_SECOND + Duration::from_secs(1), t0),
            StallAction::None
        );
        assert_eq!(
            wd.poll(true, t0 + POST_FIRST_FRAME_STALL_TIMEOUT, t0),
            StallAction::Terminate
        );
    }

    #[test]
    fn stall_watchdog_resets_when_new_frame_is_submitted() {
        let mut wd = VideoStallWatchdog::default();
        let t0 = Instant::now();

        assert_eq!(
            wd.poll(true, t0 + POST_FIRST_FRAME_IDR_FIRST, t0),
            StallAction::RequestIdr
        );
        // Alive host responds to IDR probe with a fresh frame at t0 + 6s.
        let t1 = t0 + Duration::from_secs(6);
        assert_eq!(wd.poll(true, t1, t1), StallAction::None);
        assert_eq!(
            wd.poll(true, t1 + POST_FIRST_FRAME_IDR_FIRST - Duration::from_millis(1), t1),
            StallAction::None
        );
        assert_eq!(
            wd.poll(true, t1 + POST_FIRST_FRAME_IDR_FIRST, t1),
            StallAction::RequestIdr
        );
        assert_eq!(
            wd.poll(true, t1 + POST_FIRST_FRAME_STALL_TIMEOUT, t1),
            StallAction::Terminate
        );
    }

    #[test]
    fn stall_watchdog_triggers_when_submits_continue_with_zero_output() {
        let mut wd = VideoStallWatchdog::default();
        let t0 = Instant::now();
        // Simulate 15+ seconds where decode submissions keep arriving every second,
        // but actual decoded output never advances past t0.
        let mut idr_requests = 0;
        let mut terminated_at = None;
        for sec in 1..=20 {
            let now = t0 + Duration::from_secs(sec);
            match wd.poll(true, now, t0) {
                StallAction::None => {}
                StallAction::RequestIdr => idr_requests += 1,
                StallAction::Terminate => {
                    terminated_at = Some(sec);
                    break;
                }
            }
        }
        assert_eq!(idr_requests, 2);
        assert_eq!(terminated_at, Some(15));
    }

    #[test]
    fn decode_needs_idr_enqueues_once_and_respects_120ms_cooldown() {
        let decode_needs_idr = AtomicBool::new(true);
        let mut needs_idr = false;
        let mut receiver =
            VideoReceiver::for_codec(None, 1024, [7, 1, 431, 0], crate::Codec::H264).unwrap();
        let (cmd_tx, cmd_rx) = CommandSender::channel();
        let t0 = Instant::now();
        let mut last_idr_req = t0;
        let mut stats = VideoRxStats::new(t0);

        // Within 120ms cooldown: marks needs_idr and clears flag, but does not enqueue.
        let sent = consume_decode_needs_idr(
            &decode_needs_idr,
            &mut needs_idr,
            &mut receiver,
            &cmd_tx,
            &mut last_idr_req,
            t0 + DECODE_IDR_COOLDOWN - Duration::from_millis(1),
            &mut stats,
        );
        assert!(!sent);
        assert!(needs_idr);
        assert!(!decode_needs_idr.load(Ordering::Acquire));
        assert!(cmd_rx.receiver.try_recv().is_err());

        // At 120ms: enqueues exactly one RequestIdr and updates last_idr_req.
        decode_needs_idr.store(true, Ordering::Release);
        needs_idr = false;
        let t1 = t0 + DECODE_IDR_COOLDOWN;
        let sent = consume_decode_needs_idr(
            &decode_needs_idr,
            &mut needs_idr,
            &mut receiver,
            &cmd_tx,
            &mut last_idr_req,
            t1,
            &mut stats,
        );
        assert!(sent);
        assert!(needs_idr);
        assert_eq!(last_idr_req, t1);
        assert!(matches!(
            cmd_rx.receiver.try_recv(),
            Ok(SessionCommand::RequestIdr)
        ));
        assert!(cmd_rx.receiver.try_recv().is_err());

        // Second rapid failure within 120ms of t1 must not double-enqueue.
        decode_needs_idr.store(true, Ordering::Release);
        let sent = consume_decode_needs_idr(
            &decode_needs_idr,
            &mut needs_idr,
            &mut receiver,
            &cmd_tx,
            &mut last_idr_req,
            t1 + Duration::from_millis(50),
            &mut stats,
        );
        assert!(!sent);
        assert!(cmd_rx.receiver.try_recv().is_err());
        assert_eq!(stats.idr_req_queued, 1);
    }

    #[test]
    fn transient_udp_recv_errors_continue_immediately() {
        use super::is_transient_udp_recv_error;
        use std::io;

        for kind in [
            io::ErrorKind::WouldBlock,
            io::ErrorKind::TimedOut,
            io::ErrorKind::ConnectionRefused,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::Interrupted,
        ] {
            assert!(is_transient_udp_recv_error(&io::Error::new(
                kind,
                "transient"
            )));
        }
        assert!(is_transient_udp_recv_error(&io::Error::from_raw_os_error(
            10054
        )));
        assert!(!is_transient_udp_recv_error(&io::Error::new(
            io::ErrorKind::BrokenPipe,
            "fatal"
        )));
    }

    #[test]
    fn full_decode_queue_drops_pframe_and_supersedes_idr_without_sleeping() {
        use super::{
            handle_receive_event_with_stats, AccessUnit, DecodeJob, DecodePushResult, DecodeQueue,
            ReceiveEvent,
        };

        let decode_queue = DecodeQueue::new(1);
        assert_eq!(
            decode_queue.push(DecodeJob {
                unit: AccessUnit {
                    number: 1,
                    timestamp_90khz: 3000,
                    host_latency_100us: 0,
                    keyframe: true,
                    bytes: vec![1, 2, 3],
                },
                recv_ms: 0,
                epoch: 0,
            }),
            DecodePushResult::Enqueued
        );

        let mut receiver =
            VideoReceiver::for_codec(None, 1024, [7, 1, 431, 0], crate::Codec::H264).unwrap();
        let (cmd_tx, cmd_rx) = CommandSender::channel();
        let mut needs_idr = false;
        let mut last_idr_req = Instant::now() - Duration::from_secs(1);
        let mut stats = VideoRxStats::new(Instant::now());
        let mut disconnected = false;

        // P-frame on full queue is dropped immediately without sleeping and requests IDR.
        let next = handle_receive_event_with_stats(
            ReceiveEvent::Frame(AccessUnit {
                number: 2,
                timestamp_90khz: 6000,
                host_latency_100us: 0,
                keyframe: false,
                bytes: vec![4, 5, 6],
            }),
            &mut receiver,
            &mut needs_idr,
            10,
            &decode_queue,
            &cmd_tx,
            &mut last_idr_req,
            &mut stats,
            &mut disconnected,
        );
        assert!(next.is_none());
        assert!(needs_idr);
        assert!(!disconnected);
        assert_eq!(stats.decode_q_drops, 1);
        assert_eq!(stats.idr_req_queued, 1);
        assert!(matches!(
            cmd_rx.receiver.try_recv(),
            Ok(SessionCommand::RequestIdr)
        ));

        // IDR on full queue supersedes the older buffered frame without sleeping or requesting another IDR.
        let next = handle_receive_event_with_stats(
            ReceiveEvent::Frame(AccessUnit {
                number: 3,
                timestamp_90khz: 9000,
                host_latency_100us: 0,
                keyframe: true,
                bytes: vec![7, 8, 9],
            }),
            &mut receiver,
            &mut needs_idr,
            12,
            &decode_queue,
            &cmd_tx,
            &mut last_idr_req,
            &mut stats,
            &mut disconnected,
        );
        assert!(next.is_none());
        assert!(!needs_idr);
        assert!(!disconnected);
        assert_eq!(stats.idr_req_queued, 1);
        assert_eq!(stats.decode_q_drops, 2);
        let popped = decode_queue.try_pop().unwrap();
        assert_eq!(popped.unit.number, 3);
        assert!(popped.unit.keyframe);
    }

    #[test]
    fn interleaved_full_queue_idr_preserves_post_idr_pframe_in_exact_order() {
        use super::{
            should_decode_job, AccessUnit, DecodeJob, DecodePushResult, DecodeQueue,
        };
        use std::sync::{atomic::AtomicU64, Arc, Barrier};
        use std::thread;

        let make_job = |number: u32, keyframe: bool| DecodeJob {
            unit: AccessUnit {
                number,
                timestamp_90khz: number * 3000,
                host_latency_100us: 0,
                keyframe,
                bytes: vec![number as u8],
            },
            recv_ms: number as i64,
            epoch: 0,
        };

        let queue = Arc::new(DecodeQueue::new(2));
        let popped_first = Arc::new(Barrier::new(2));
        let post_idr_enqueued = Arc::new(Barrier::new(2));
        let decode_needs_idr = Arc::new(AtomicBool::new(false));
        let consumer_drops = Arc::new(AtomicU64::new(0));

        // Prime initial frame F0 so consumer pops it and pauses while decoding it.
        assert_eq!(queue.push(make_job(0, true)), DecodePushResult::Enqueued);

        let c_queue = Arc::clone(&queue);
        let c_popped = Arc::clone(&popped_first);
        let c_resume = Arc::clone(&post_idr_enqueued);
        let c_needs_idr = Arc::clone(&decode_needs_idr);
        let c_drops = Arc::clone(&consumer_drops);
        let consumer = thread::spawn(move || {
            let mut decoded = Vec::new();
            let mut wait_idr = false;
            let mut active_epoch = None;
            while let Some(job) = c_queue.pop() {
                if should_decode_job(&job, &mut wait_idr, &mut active_epoch, &c_needs_idr, &c_drops)
                {
                    decoded.push((job.unit.number, job.unit.keyframe));
                }
                if job.unit.number == 0 {
                    c_popped.wait();
                    c_resume.wait();
                }
            }
            decoded
        });

        // Wait until consumer has popped old frame F0 and is busy decoding it.
        popped_first.wait();

        // Fill queue to capacity with old frames F1, F2.
        assert_eq!(queue.push(make_job(1, false)), DecodePushResult::Enqueued);
        assert_eq!(queue.push(make_job(2, false)), DecodePushResult::Enqueued);

        // IDR F3 arrives while queue is full -> drops only older frames (F1, F2).
        assert_eq!(
            queue.push(make_job(3, true)),
            DecodePushResult::Superseded(2)
        );
        // Producer enqueues P-frame F4 immediately after IDR F3 before consumer pops again.
        assert_eq!(queue.push(make_job(4, false)), DecodePushResult::Enqueued);

        // Let consumer proceed and close queue after F4.
        post_idr_enqueued.wait();
        queue.close();

        let decoded = consumer.join().unwrap();
        assert_eq!(
            decoded,
            vec![(0, true), (3, true), (4, false)],
            "consumer must switch to IDR F3 without dropping post-IDR P-frame F4"
        );
        assert_eq!(consumer_drops.load(Ordering::Relaxed), 0);
        assert!(!decode_needs_idr.load(Ordering::Acquire));
    }

    #[test]
    fn consumer_wait_idr_drops_stale_pframes_and_counts_consumer_drops() {
        use super::{should_decode_job, AccessUnit, DecodeJob};
        use std::sync::atomic::AtomicU64;

        let make_job = |number: u32, keyframe: bool, epoch: u64| DecodeJob {
            unit: AccessUnit {
                number,
                timestamp_90khz: number * 3000,
                host_latency_100us: 0,
                keyframe,
                bytes: vec![number as u8],
            },
            recv_ms: number as i64,
            epoch,
        };

        let mut wait_idr = true;
        let mut active_epoch = Some(1);
        let decode_needs_idr = AtomicBool::new(false);
        let consumer_drops = AtomicU64::new(0);

        // Two P-frames while wait_idr is true are dropped and counted on consumer side.
        assert!(!should_decode_job(
            &make_job(10, false, 1),
            &mut wait_idr,
            &mut active_epoch,
            &decode_needs_idr,
            &consumer_drops,
        ));
        assert!(!should_decode_job(
            &make_job(11, false, 1),
            &mut wait_idr,
            &mut active_epoch,
            &decode_needs_idr,
            &consumer_drops,
        ));
        assert_eq!(consumer_drops.load(Ordering::Relaxed), 2);

        // IDR clears wait_idr and advances active_epoch.
        assert!(should_decode_job(
            &make_job(12, true, 2),
            &mut wait_idr,
            &mut active_epoch,
            &decode_needs_idr,
            &consumer_drops,
        ));
        assert!(!wait_idr);
        assert_eq!(active_epoch, Some(2));

        // Mismatched-epoch P-frame re-triggers wait_idr and decode_needs_idr and counts drop.
        assert!(!should_decode_job(
            &make_job(13, false, 1),
            &mut wait_idr,
            &mut active_epoch,
            &decode_needs_idr,
            &consumer_drops,
        ));
        assert!(wait_idr);
        assert!(decode_needs_idr.load(Ordering::Acquire));
        assert_eq!(consumer_drops.load(Ordering::Relaxed), 3);
    }
}
