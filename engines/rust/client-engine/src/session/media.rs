use std::{
    io,
    net::UdpSocket,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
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

pub(super) struct DecodeJob {
    pub(super) unit: AccessUnit,
    pub(super) recv_ms: i64,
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
    let (decode_tx, decode_rx) = mpsc::sync_channel::<DecodeJob>(DECODE_QUEUE_CAPACITY);
    let first_frame_decoded = Arc::new(AtomicBool::new(false));

    let dec_stopped = Arc::clone(&stopped);
    let dec_first_decoded = Arc::clone(&first_frame_decoded);
    let dec_telemetry = Arc::clone(&telemetry);
    let dec_cmd_tx = cmd_tx.clone();
    let decode_thread = match thread::Builder::new()
        .name("pl-video-dec".into())
        .spawn(move || {
            let Some(mut video_sink) = platform::bridge().and_then(|b| b.open_video_sink()) else {
                return;
            };
            let mut wait_idr = false;
            while let Ok(job) = decode_rx.recv() {
                if dec_stopped.load(Ordering::Acquire) {
                    break;
                }
                if job.unit.keyframe {
                    wait_idr = false;
                } else if wait_idr {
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
                        failed_idr = true;
                        break;
                    }
                    submitted_picture |= utype == crate::receive::BUFFER_TYPE_PICDATA;
                }
                if failed_idr || !submitted_picture {
                    wait_idr = true;
                    dec_telemetry.decode_needs_idr.store(true, Ordering::Release);
                    let _ = dec_cmd_tx.enqueue(SessionCommand::RequestIdr, true);
                } else {
                    dec_first_decoded.store(true, Ordering::Release);
                    dec_telemetry
                        .video_frames_decoded
                        .store(job.unit.number, Ordering::Release);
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

    let started = Instant::now();
    let mut last_ping = started;
    let mut last_idr_req = started;
    let mut any_traffic = false;
    let mut needs_idr = true;
    let mut dgram = [0u8; 4096];
    let mut window_started = started;
    let mut window_bytes = 0u64;
    let mut progress = VideoFrameProgress::default();
    let mut window_baseline = (0_u64, 0_u64);
    let mut partial_frame_since: Option<(u32, Instant)> = None;

    while !stopped.load(Ordering::Acquire) {
        if decode_thread.is_finished() || (!first_frame_decoded.load(Ordering::Acquire)
            && started.elapsed() >= Duration::from_secs(12)) {
            if wait_until_started(&start_gate)
                && !stopped.load(Ordering::Acquire)
                && !terminated.swap(true, Ordering::AcqRel)
            {
                platform::cl_connection_terminated_async(if any_traffic { -101 } else { -100 });
            }
            break;
        }
        if telemetry.decode_needs_idr.swap(false, Ordering::AcqRel) {
            needs_idr = true;
            receiver.require_keyframe();
            last_idr_req = Instant::now();
        }
        match partial_frame_since {
            Some((pending_num, since)) => {
                if receiver.pending_frame_number() != Some(pending_num) {
                    partial_frame_since = receiver
                        .pending_frame_number()
                        .map(|num| (num, Instant::now()));
                } else if since.elapsed() >= Duration::from_millis(120) {
                    if receiver.expire_pending() {
                        needs_idr = true;
                        let recv_ms = monotonic_millis();
                        let mut disconnected = false;
                        let mut next_ev = receiver.pop_ready();
                        while let Some(ev) = next_ev.take() {
                            next_ev = handle_receive_event(
                                ev,
                                receiver,
                                &mut needs_idr,
                                recv_ms,
                                &decode_tx,
                                &cmd_tx,
                                &mut last_idr_req,
                                &stopped,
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
                            let _ = cmd_tx.enqueue(SessionCommand::RequestIdr, true);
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
            let _ = cmd_tx.enqueue(SessionCommand::RequestIdr, true);
            last_idr_req = Instant::now();
        }

        match sock.recv(&mut dgram) {
            Ok(first_n) if first_n > 0 => {
                any_traffic = true;
                let mut disconnected = false;
                drain_udp_burst(&sock, &mut dgram, first_n, &stopped, |packet| {
                    let n = packet.len();
                    let recv_ms = monotonic_millis();
                    let mut next_ev = Some(receiver.push(packet));
                    while let Some(ev) = next_ev.take() {
                        if !matches!(ev, ReceiveEvent::Discarded) {
                            window_bytes += n as u64;
                            if let Some(seen) = receiver.latest_seen_frame() {
                                if progress.update(seen, receiver.last_assembled()) {
                                    telemetry.video_frames_seen.store(seen, Ordering::Relaxed);
                                    if let Ok(mut slot) = telemetry.video_progress.lock() {
                                        *slot = Some((progress.observed, progress.assembled));
                                    }
                                }
                            }
                        }
                        if telemetry.decode_needs_idr.swap(false, Ordering::AcqRel) {
                            needs_idr = true;
                            receiver.require_keyframe();
                            if last_idr_req.elapsed() >= Duration::from_millis(120) {
                                let _ = cmd_tx.enqueue(SessionCommand::RequestIdr, true);
                                last_idr_req = Instant::now();
                            }
                        }
                        next_ev = handle_receive_event(
                            ev,
                            receiver,
                            &mut needs_idr,
                            recv_ms,
                            &decode_tx,
                            &cmd_tx,
                            &mut last_idr_req,
                            &stopped,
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
            Err(ref err) if matches!(err.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
            _ => {
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    drop(decode_tx);
    let _ = decode_thread.join();
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_receive_event(
    ev: ReceiveEvent,
    receiver: &mut VideoReceiver,
    needs_idr: &mut bool,
    recv_ms: i64,
    decode_tx: &mpsc::SyncSender<DecodeJob>,
    cmd_tx: &CommandSender,
    last_idr_req: &mut Instant,
    stopped: &AtomicBool,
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
            let mut job = DecodeJob { unit, recv_ms };
            let mut queued = false;
            let retry_limit = if is_keyframe { 20 } else { 0 };
            for attempt in 0..=retry_limit {
                match decode_tx.try_send(job) {
                    Ok(()) => {
                        queued = true;
                        break;
                    }
                    Err(mpsc::TrySendError::Full(returned)) => {
                        job = returned;
                        if attempt == retry_limit || stopped.load(Ordering::Acquire) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(mpsc::TrySendError::Disconnected(_)) => {
                        *disconnected = true;
                        break;
                    }
                }
            }
            if *disconnected {
                return None;
            }
            if !queued {
                *needs_idr = true;
                receiver.require_keyframe();
                let next_ev = receiver.pop_ready();
                let next_is_idr = matches!(&next_ev, Some(ReceiveEvent::Frame(u)) if u.keyframe);
                if !next_is_idr && last_idr_req.elapsed() >= Duration::from_millis(120) {
                    let _ = cmd_tx.enqueue(SessionCommand::RequestIdr, true);
                    *last_idr_req = Instant::now();
                }
                return next_ev;
            }
            receiver.pop_ready()
        }
        ReceiveEvent::NeedKeyframe => {
            *needs_idr = true;
            let next_ev = receiver.pop_ready();
            let next_is_idr = matches!(&next_ev, Some(ReceiveEvent::Frame(u)) if u.keyframe);
            if !next_is_idr && last_idr_req.elapsed() >= Duration::from_millis(120) {
                let _ = cmd_tx.enqueue(SessionCommand::RequestIdr, true);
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
    let Some(mut audio_sink) = platform::bridge().and_then(|b| b.open_audio_sink(default_pcm_len)) else {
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
            Err(ref err) if matches!(err.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
            _ => {
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}
