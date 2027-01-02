#[test]
fn queued_key_transitions_survive_motion_backlog_in_order() {
    use super::state::CommandSender;
    use super::SessionCommand;
    let (tx, rx) = CommandSender::channel();
    for _ in 0..512 { tx.try_send(SessionCommand::RequestIdr).unwrap(); }
    assert!(tx.try_send(SessionCommand::RequestIdr).is_err());
    for marker in [1, 2] {
        tx.enqueue(SessionCommand::Input { bytes: vec![marker], channel: 2, reliable: true }, true).unwrap();
    }
    let keys: Vec<_> = rx.receiver.try_iter().filter_map(|cmd| match cmd {
        SessionCommand::Input { bytes, .. } => Some(bytes[0]),
        _ => None,
    }).collect();
    assert_eq!(keys, [1, 2]);
}

#[test]
fn long_paste_and_following_key_stay_ordered_under_motion_load() {
    use super::input::utf8_input_packet;
    use super::state::CommandSender;
    use super::SessionCommand;
    let (tx, rx) = CommandSender::channel();
    for _ in 0..512 { tx.try_send(SessionCommand::RequestIdr).unwrap(); }
    let pasted = "Room 12: 中文🎮\n".repeat(2200);
    tx.enqueue(SessionCommand::Utf8Text(pasted.clone()), true).unwrap();
    tx.enqueue(SessionCommand::Input { bytes: vec![13], channel: 2, reliable: true }, true).unwrap();
    let mut queued = rx.receiver.try_iter().skip(512);
    let Some(SessionCommand::Utf8Text(text)) = queued.next() else { panic!("paste missing") };
    let mut cursor = 0;
    let mut received = String::new();
    let mut frames = 0;
    while cursor < text.len() {
        let packet = utf8_input_packet(&text, &mut cursor);
        assert_eq!(u32::from_be_bytes(packet[..4].try_into().unwrap()) as usize, packet.len() - 4);
        assert_eq!(&packet[4..8], &0x17u32.to_le_bytes());
        assert!((1..=32).contains(&(packet.len() - 8)));
        received.push_str(std::str::from_utf8(&packet[8..]).unwrap());
        frames += 1;
    }
    assert!(frames > 512);
    assert_eq!(received, pasted);
    assert!(matches!(queued.next(), Some(SessionCommand::Input { bytes, .. }) if bytes == [13]));
    assert!(queued.next().is_none());
}

#[test]
fn frame_progress_handles_fragmentation_gaps_and_wrap() {
    let mut progress = super::state::VideoFrameProgress::default();
    assert!(progress.update(u32::MAX - 1, None));
    assert!(!progress.update(u32::MAX - 1, None));
    assert!(progress.update(0, None));
    assert!(!progress.update(u32::MAX, None));
    assert!(progress.update(0, Some(0)));
    assert!(!progress.update(0, Some(0)));
    assert_eq!((progress.observed, progress.assembled), (3, 1));
    assert!(progress.update(601, Some(0)));
    assert!(progress.update(602, Some(602)));
    assert_eq!((progress.observed, progress.assembled), (605, 2));
}

use super::state::{AbsolutePointer, AbsolutePointerInput::*};

fn absolute_words(packet: [u8; 18]) -> [i16; 5] {
    assert_eq!(packet[..8], [0, 0, 0, 14, 5, 0, 0, 0]);
    [8, 10, 12, 14, 16].map(|index| i16::from_be_bytes([packet[index], packet[index + 1]]))
}

#[test]
fn relative_motion_in_absolute_mode_accumulates_from_session_center() {
    let mut pointer = AbsolutePointer::default();
    for (delta, expected) in [([8, -4], [58, 21]), ([-3, 2], [55, 23]), ([0, -1], [55, 22])] {
        let result = pointer.packet(Delta(delta), [100, 50]).unwrap();
        assert_eq!(absolute_words(result), [expected[0], expected[1], 0, 99, 49]);
    }
}

#[test]
fn absolute_position_anchors_later_deltas_across_reference_sizes_and_edges() {
    let mut pointer = AbsolutePointer::default();
    let anchor = pointer.packet(Position([20, 30]), [101, 51]).unwrap();
    assert_eq!(absolute_words(anchor), [20, 30, 0, 100, 50]);
    assert!(pointer.packet(Delta([8, 8]), [1, 51]).is_none());
    let resized = pointer.packet(Delta([-5, 5]), [201, 101]).unwrap();
    assert_eq!(absolute_words(resized), [35, 65, 0, 200, 100]);
    let clamped = pointer.packet(Delta([i16::MAX, i16::MIN]), [201, 101]).unwrap();
    assert_eq!(absolute_words(clamped), [200, 0, 0, 200, 100]);
    let inward = pointer.packet(Delta([-1, 1]), [201, 101]).unwrap();
    assert_eq!(absolute_words(inward), [199, 1, 0, 200, 100]);
}

#[test]
fn gamepad_button_and_neutral_transitions_bypass_motion_cap() {
    use super::input::pad_state_transition;
    use super::state::CommandSender;
    use super::SessionCommand;
    use piulink_wire::gamepad::Pad;
    use std::sync::Mutex;

    let state = Mutex::new([(0u16, 0u32, false); 16]);
    let (tx, _rx) = CommandSender::channel();
    for _ in 0..512 {
        tx.try_send(SessionCommand::RequestIdr).unwrap();
    }
    // First arrival / mask change is a transition.
    let p_mask = Pad { slot: 0, mask: 1, buttons: 0, lt: 0, rt: 0, axes: [0; 4] };
    assert!(pad_state_transition(&state, 0, &p_mask));
    // Continuous analog motion is NOT a transition (sheddable under backlog).
    let p_move1 = Pad { slot: 0, mask: 1, buttons: 0, lt: 10, rt: 0, axes: [500, 0, 0, 0] };
    assert!(!pad_state_transition(&state, 0, &p_move1));
    assert!(tx.enqueue(SessionCommand::Input { bytes: vec![1], channel: 0x10, reliable: true }, false).is_err());
    // Button press & release ARE transitions (delivered under backlog).
    let p_btn = Pad { slot: 0, mask: 1, buttons: 0x1000, lt: 10, rt: 0, axes: [500, 0, 0, 0] };
    assert!(pad_state_transition(&state, 0, &p_btn));
    assert!(tx.enqueue(SessionCommand::Input { bytes: vec![2], channel: 0x10, reliable: true }, true).is_ok());
    let p_rel = Pad { slot: 0, mask: 1, buttons: 0, lt: 10, rt: 0, axes: [500, 0, 0, 0] };
    assert!(pad_state_transition(&state, 0, &p_rel));
    // Returning analog sticks/triggers to neutral IS a transition.
    let p_zero = Pad { slot: 0, mask: 1, buttons: 0, lt: 0, rt: 0, axes: [0; 4] };
    assert!(pad_state_transition(&state, 0, &p_zero));
    // Repeated idle zero is NOT a transition.
    assert!(!pad_state_transition(&state, 0, &p_zero));
}

fn make_modern_video_shard(
    frame_number: u32,
    frame_type: u8,
    shard_index: u8,
    total_shards: u8,
    packet_size: usize,
    payload: &[u8],
) -> Vec<u8> {
    let shard_size = packet_size + 12 + 4;
    let mut buf = vec![0u8; shard_size];
    buf[0] = 0x90;
    let seq = (frame_number as u16)
        .wrapping_mul(16)
        .wrapping_add(shard_index as u16);
    buf[2..4].copy_from_slice(&seq.to_be_bytes());
    buf[4..8].copy_from_slice(&(frame_number * 3000).to_be_bytes());
    let mut flags = 0u8;
    if shard_index == 0 {
        flags |= 0x04;
    }
    if shard_index + 1 == total_shards {
        flags |= 0x02;
    }
    let fec_info: u32 = ((shard_index as u32) << 12) | ((total_shards as u32) << 22);
    buf[20..24].copy_from_slice(&frame_number.to_le_bytes());
    buf[24] = flags;
    buf[26] = 0x10;
    buf[28..32].copy_from_slice(&fec_info.to_le_bytes());
    let mut cursor = 32;
    if shard_index == 0 {
        buf[cursor] = 0x01;
        buf[cursor + 3] = frame_type;
        cursor += 8;
    }
    let copy_len = payload.len().min(buf.len() - cursor);
    buf[cursor..cursor + copy_len].copy_from_slice(&payload[..copy_len]);
    buf
}

#[test]
fn full_decode_queue_on_pframe_defers_pop_ready_so_promoted_idr_clears_receiver_needs_keyframe()
{
    use super::media::{handle_receive_event, DecodeJob, DecodePushResult, DecodeQueue};
    use super::state::CommandSender;
    use crate::receive::{AccessUnit, ReceiveEvent, VideoReceiver};
    use crate::Codec;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    let packet_size = 64u32;
    let mut receiver =
        VideoReceiver::for_codec(None, packet_size, [7, 1, 450, -1], Codec::H264).unwrap();
    let decode_queue = DecodeQueue::new(1);
    let (cmd_tx, cmd_rx) = CommandSender::channel();
    let stopped = AtomicBool::new(false);
    let mut needs_idr = false;
    let mut last_idr_req = Instant::now() - Duration::from_secs(1);
    let mut disconnected = false;

    // Frame 1: initial IDR establishes receiver baseline (needs_keyframe = false).
    let mut f1 = make_modern_video_shard(1, 2, 0, 1, packet_size as usize, &[0, 0, 0, 1, 0x65]);
    assert!(matches!(receiver.push(&mut f1), ReceiveEvent::Frame(u) if u.keyframe));

    // Frame 2 (2-shard P-frame) shard 0 arrives; then Frame 3 (1-shard IDR) arrives in next_frame.
    let mut f2_s0 =
        make_modern_video_shard(2, 1, 0, 2, packet_size as usize, &[0, 0, 0, 1, 0x41]);
    assert!(matches!(receiver.push(&mut f2_s0), ReceiveEvent::Pending));
    let mut f3_idr =
        make_modern_video_shard(3, 2, 0, 1, packet_size as usize, &[0, 0, 0, 1, 0x65]);
    assert!(matches!(receiver.push(&mut f3_idr), ReceiveEvent::Pending));

    // Fill decode_queue so P-frame 2 hits DecodePushResult::Full.
    assert_eq!(
        decode_queue.push(DecodeJob {
            unit: AccessUnit {
                number: 0,
                timestamp_90khz: 0,
                host_latency_100us: 0,
                keyframe: false,
                bytes: vec![],
            },
            recv_ms: 0,
            epoch: 0,
        }),
        DecodePushResult::Enqueued
    );

    // Frame 2 shard 1 completes P-frame 2 and promotes ready IDR 3 to receiver.frame.
    let mut f2_s1 = make_modern_video_shard(2, 1, 1, 2, packet_size as usize, &[0xaa]);
    let ev2 = receiver.push(&mut f2_s1);
    assert!(matches!(&ev2, ReceiveEvent::Frame(u) if u.number == 2 && !u.keyframe));

    let next = handle_receive_event(
        ev2,
        &mut receiver,
        &mut needs_idr,
        10,
        &decode_queue,
        &cmd_tx,
        &mut last_idr_req,
        &stopped,
        &mut disconnected,
    );
    // Deferred pop_ready() yields promoted IDR 3 AFTER require_keyframe(), clearing receiver.needs_keyframe.
    assert!(matches!(&next, Some(ReceiveEvent::Frame(u)) if u.number == 3 && u.keyframe));
    assert!(
        cmd_rx.receiver.try_recv().is_err(),
        "no spurious RequestIdr when IDR 3 is already ready"
    );

    // Free decode_queue slot and process promoted IDR 3.
    let _ = decode_queue.try_pop().unwrap();
    let after_idr = handle_receive_event(
        next.unwrap(),
        &mut receiver,
        &mut needs_idr,
        11,
        &decode_queue,
        &cmd_tx,
        &mut last_idr_req,
        &stopped,
        &mut disconnected,
    );
    assert!(after_idr.is_none());
    assert!(!needs_idr);
    let decoded_idr = decode_queue.try_pop().unwrap();
    assert_eq!(decoded_idr.unit.number, 3);
    assert!(decoded_idr.unit.keyframe);

    // Subsequent P-frame 4 must NOT be dropped as NeedKeyframe!
    let mut f4 = make_modern_video_shard(4, 1, 0, 1, packet_size as usize, &[0, 0, 0, 1, 0x41]);
    assert!(matches!(receiver.push(&mut f4), ReceiveEvent::Frame(u) if u.number == 4));
}

#[test]
fn need_keyframe_drains_ready_promoted_idr_without_spurious_request_idr() {
    use super::media::{handle_receive_event, DecodeQueue};
    use super::state::CommandSender;
    use crate::receive::{ReceiveEvent, VideoReceiver};
    use crate::Codec;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    let packet_size = 64u32;
    let mut receiver =
        VideoReceiver::for_codec(None, packet_size, [7, 1, 450, -1], Codec::H264).unwrap();
    let decode_queue = DecodeQueue::new(4);
    let (cmd_tx, cmd_rx) = CommandSender::channel();
    let stopped = AtomicBool::new(false);
    let mut needs_idr = true;
    let mut last_idr_req = Instant::now() - Duration::from_secs(1);
    let mut disconnected = false;

    // Frame 1 IDR establishes baseline (`needs_keyframe = false`, `completed = Some(1)`).
    let mut f0_idr =
        make_modern_video_shard(1, 2, 0, 1, packet_size as usize, &[0, 0, 0, 1, 0x65]);
    assert!(matches!(receiver.push(&mut f0_idr), ReceiveEvent::Frame(u) if u.keyframe));
    let mut needs_idr = false;

    // Frame 2 is lost on wire; P-frame 3 shard 0 arrives (`gap = 2 <= 4`, so `needs_keyframe` stays false),
    // then complete IDR 4 arrives behind incomplete P-frame 3 in `receiver.frames`.
    let mut f3_s0 =
        make_modern_video_shard(3, 1, 0, 2, packet_size as usize, &[0, 0, 0, 1, 0x41]);
    assert!(matches!(receiver.push(&mut f3_s0), ReceiveEvent::Pending));
    let mut f4_idr =
        make_modern_video_shard(4, 2, 0, 1, packet_size as usize, &[0, 0, 0, 1, 0x65]);
    assert!(matches!(receiver.push(&mut f4_idr), ReceiveEvent::Pending));

    // P-frame 3 shard 1 completes P-frame 3 -> gap 1->3 sets `needs_keyframe = true` and emits NeedKeyframe
    // while ready IDR 4 sits at the head of `receiver.frames`.
    let mut f3_s1 = make_modern_video_shard(3, 1, 1, 2, packet_size as usize, &[0xbb]);
    let ev1 = receiver.push(&mut f3_s1);
    assert!(matches!(ev1, ReceiveEvent::NeedKeyframe));

    let next = handle_receive_event(
        ev1,
        &mut receiver,
        &mut needs_idr,
        20,
        &decode_queue,
        &cmd_tx,
        &mut last_idr_req,
        &stopped,
        &mut disconnected,
    );
    assert!(matches!(&next, Some(ReceiveEvent::Frame(u)) if u.number == 4 && u.keyframe));
    assert!(
        cmd_rx.receiver.try_recv().is_err(),
        "must not emit spurious RequestIdr when pop_ready() yields an IDR"
    );

    let after_idr = handle_receive_event(
        next.unwrap(),
        &mut receiver,
        &mut needs_idr,
        21,
        &decode_queue,
        &cmd_tx,
        &mut last_idr_req,
        &stopped,
        &mut disconnected,
    );
    assert!(after_idr.is_none());
    assert!(!needs_idr);
    let queued = decode_queue.try_pop().unwrap();
    assert_eq!(queued.unit.number, 4);
    assert!(queued.unit.keyframe);
}

#[test]
fn utf8_send_queue_error_propagates_fatal_without_dropping_leading_chunk() {
    use super::control::{drain_control_commands, ControlCommandSink};
    use super::state::CommandSender;
    use super::SessionCommand;
    use std::io;

    struct FailingFirstChunkSink {
        attempts: usize,
        delivered: Vec<String>,
    }

    impl ControlCommandSink for FailingFirstChunkSink {
        fn send_input(&mut self, body: &[u8], _channel: u8, _reliable: bool) -> io::Result<()> {
            self.attempts += 1;
            if self.attempts == 1 {
                return Err(io::Error::other("enet peer channel closed"));
            }
            self.delivered
                .push(std::str::from_utf8(&body[8..]).unwrap().to_string());
            Ok(())
        }

        fn send_piulink_control(&mut self, _op: i32, _val: i32) -> io::Result<()> {
            Ok(())
        }

        fn request_idr(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let (tx, rx) = CommandSender::channel();
    let text = "LEADING-CHUNK-0123456789-ABCDEFG|TRAILING-CHUNK-9876543210".to_string();
    tx.enqueue(SessionCommand::Utf8Text(text.clone()), true)
        .unwrap();

    let mut sink = FailingFirstChunkSink {
        attempts: 0,
        delivered: Vec::new(),
    };
    let mut pending_cmd = None;
    let mut sending_text = None;
    let mut manual_op1_seen = false;
    let mut manual_op2_inflight = 0usize;

    let idr_sent = std::sync::atomic::AtomicU64::new(0);
    let idr_failed = std::sync::atomic::AtomicU64::new(0);
    let (flushed, send_fatal) = drain_control_commands(
        &mut sink,
        &rx,
        &mut pending_cmd,
        &mut sending_text,
        &mut manual_op1_seen,
        &mut manual_op2_inflight,
        &idr_sent,
        &idr_failed,
    );

    assert!(
        send_fatal,
        "non-BrokenPipe io::ErrorKind::Other queue error must surface as fatal connection failure"
    );
    assert!(!flushed);
    assert_eq!(sink.attempts, 1, "must abort immediately after failing first chunk");
    assert!(
        sink.delivered.is_empty(),
        "trailing chunks must not be sent after first chunk fails: {:?}",
        sink.delivered
    );
    assert_eq!(
        sending_text.as_ref().map(|(_, cursor)| *cursor),
        Some(0),
        "cursor must not advance past failed leading chunk"
    );
}

#[test]
fn idr_request_metrics_distinguish_queued_sent_and_failed() {
    use super::control::{drain_control_commands, ControlCommandSink};
    use super::state::CommandSender;
    use super::SessionCommand;
    use std::io;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct ScriptedIdrSink {
        results: std::collections::VecDeque<io::Result<()>>,
    }

    impl ControlCommandSink for ScriptedIdrSink {
        fn send_input(&mut self, _body: &[u8], _channel: u8, _reliable: bool) -> io::Result<()> {
            Ok(())
        }

        fn send_piulink_control(&mut self, _op: i32, _val: i32) -> io::Result<()> {
            Ok(())
        }

        fn request_idr(&mut self) -> io::Result<()> {
            self.results.pop_front().unwrap_or(Ok(()))
        }
    }

    let (tx, rx) = CommandSender::channel();
    tx.enqueue(SessionCommand::RequestIdr, true).unwrap();
    tx.enqueue(SessionCommand::RequestIdr, true).unwrap();
    tx.enqueue(SessionCommand::RequestIdr, true).unwrap();

    let mut sink = ScriptedIdrSink {
        results: std::collections::VecDeque::from([
            Ok(()),
            Err(io::Error::new(io::ErrorKind::WouldBlock, "transient")),
            Ok(()),
            Err(io::Error::other("peer closed")),
        ]),
    };
    let mut pending_cmd = None;
    let mut sending_text = None;
    let mut manual_op1_seen = false;
    let mut manual_op2_inflight = 0usize;
    let idr_sent = AtomicU64::new(0);
    let idr_failed = AtomicU64::new(0);

    // First drain: 1st RequestIdr succeeds (sent=1), 2nd hits WouldBlock (failed=1, stays pending).
    let (flushed, send_fatal) = drain_control_commands(
        &mut sink,
        &rx,
        &mut pending_cmd,
        &mut sending_text,
        &mut manual_op1_seen,
        &mut manual_op2_inflight,
        &idr_sent,
        &idr_failed,
    );
    assert!(flushed);
    assert!(!send_fatal);
    assert!(matches!(pending_cmd, Some(SessionCommand::RequestIdr)));
    assert_eq!(idr_sent.load(Ordering::Relaxed), 1);
    assert_eq!(idr_failed.load(Ordering::Relaxed), 1);

    // Second drain: retried 2nd RequestIdr succeeds (sent=2), 3rd hits fatal error (failed=2, send_fatal=true).
    let (flushed, send_fatal) = drain_control_commands(
        &mut sink,
        &rx,
        &mut pending_cmd,
        &mut sending_text,
        &mut manual_op1_seen,
        &mut manual_op2_inflight,
        &idr_sent,
        &idr_failed,
    );
    assert!(flushed);
    assert!(send_fatal);
    assert_eq!(idr_sent.load(Ordering::Relaxed), 2);
    assert_eq!(idr_failed.load(Ordering::Relaxed), 2);
}

#[test]
fn request_idr_bypasses_motion_backlog_limit_in_handle_receive_event() {
    use super::media::{handle_receive_event, DecodeQueue};
    use super::state::CommandSender;
    use super::SessionCommand;
    use crate::receive::{ReceiveEvent, VideoReceiver};
    use crate::Codec;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    let packet_size = 64u32;
    let mut receiver =
        VideoReceiver::for_codec(None, packet_size, [7, 1, 450, -1], Codec::H264).unwrap();
    let decode_queue = DecodeQueue::new(4);
    let (cmd_tx, cmd_rx) = CommandSender::channel();
    for _ in 0..512 {
        cmd_tx
            .try_send(SessionCommand::Input {
                bytes: vec![0; 4],
                channel: 0,
                reliable: false,
            })
            .unwrap();
    }
    assert!(cmd_tx
        .try_send(SessionCommand::Input {
            bytes: vec![0; 4],
            channel: 0,
            reliable: false,
        })
        .is_err());

    let mut needs_idr = false;
    let mut last_idr_req = Instant::now() - Duration::from_secs(1);
    let stopped = AtomicBool::new(false);
    let mut disconnected = false;

    let next = handle_receive_event(
        ReceiveEvent::NeedKeyframe,
        &mut receiver,
        &mut needs_idr,
        100,
        &decode_queue,
        &cmd_tx,
        &mut last_idr_req,
        &stopped,
        &mut disconnected,
    );
    assert!(next.is_none());
    assert!(needs_idr);

    let mut saw_idr = false;
    while let Ok(cmd) = cmd_rx.receiver.try_recv() {
        if matches!(cmd, SessionCommand::RequestIdr) {
            saw_idr = true;
        }
    }
    assert!(
        saw_idr,
        "RequestIdr must still be enqueued even when high-frequency input fills the 512 backlog"
    );
}

#[test]
fn lan_video_tuning_uses_4mib_rcvbuf_8_slot_decode_queue_and_nonblocking_burst_drain() {
    use super::connect::{MEDIA_UDP_RCVBUF_BYTES, MEDIA_UDP_READ_TIMEOUT};
    use super::media::{drain_udp_burst, DECODE_QUEUE_CAPACITY};
    use std::net::UdpSocket;
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;

    assert_eq!(MEDIA_UDP_RCVBUF_BYTES, 4 * 1024 * 1024);
    assert_eq!(DECODE_QUEUE_CAPACITY, 8);

    let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
    rx.set_read_timeout(Some(MEDIA_UDP_READ_TIMEOUT)).unwrap();
    let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
    tx.connect(rx.local_addr().unwrap()).unwrap();

    for idx in 0u8..5 {
        tx.send(&[idx, idx.wrapping_add(1)]).unwrap();
    }

    let mut dgram = [0u8; 64];
    let first_n = rx.recv(&mut dgram).unwrap();
    let stopped = AtomicBool::new(false);
    let mut drained = Vec::new();
    drain_udp_burst(&rx, &mut dgram, first_n, &stopped, |pkt| {
        drained.push(pkt[0]);
        true
    });

    assert_eq!(drained, vec![0, 1, 2, 3, 4]);
    // Verify blocking read timeout was restored after burst drain.
    assert_eq!(rx.read_timeout().unwrap(), Some(MEDIA_UDP_READ_TIMEOUT));
    assert!(rx.read_timeout().unwrap().unwrap() <= Duration::from_millis(50));
}

#[test]
fn monotonic_millis_is_non_decreasing_and_not_unix_epoch_wall_clock() {
    use super::state::monotonic_millis;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let t0 = monotonic_millis();
    std::thread::sleep(Duration::from_millis(2));
    let t1 = monotonic_millis();
    assert!(t0 >= 0);
    assert!(t1 >= t0, "monotonic_millis regressed: {t0} -> {t1}");

    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    // Monotonic uptime must not match Unix wall-clock epoch (~1.7e12 ms).
    assert!(
        (unix_ms - t1).abs() > 1_000_000_000,
        "monotonic_millis ({t1}) looks like Unix wall-clock ({unix_ms})"
    );
}

#[test]
fn callback_reentrancy_stop_connection_and_rapid_reconnect_do_not_deadlock_or_misreport_dns() {
    let _test_guard = super::ENGINE_GLOBAL_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    use crate::platform::{register_platform_bridge, AudioSink, ClientPlatformBridge, VideoSink};
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc,
    };
    use std::time::{Duration, Instant};

    struct ReentrantStopBridge {
        stop_on_stage: bool,
        stage_starts: AtomicUsize,
        stage_failures: AtomicUsize,
    }

    impl ClientPlatformBridge for ReentrantStopBridge {
        fn cl_stage_starting(&self, _stage: i32) {
            self.stage_starts.fetch_add(1, Ordering::SeqCst);
            if self.stop_on_stage {
                super::stop_connection();
            }
        }
        fn cl_stage_complete(&self, _stage: i32) {}
        fn cl_stage_failed(&self, _stage: i32, _error_code: i32) {
            self.stage_failures.fetch_add(1, Ordering::SeqCst);
        }
        fn cl_connection_started(&self) {
            super::stop_connection();
        }
        fn cl_connection_terminated_async(&self, _error_code: i32) {}
        fn cl_rumble(&self, _controller: u16, _low_freq: u16, _high_freq: u16) {}
        fn cl_connection_status_update(&self, _status: i32) {}
        fn cl_set_hdr_mode(&self, _enabled: bool, _metadata_le_bytes: Option<&[u8]>) {}
        fn cl_rumble_triggers(&self, _controller: u16, _left: u16, _right: u16) {}
        fn cl_set_motion_event_state(&self, _controller: u16, _motion_type: u8, _report_rate_hz: u16) {}
        fn cl_set_controller_led(&self, _controller: u16, _r: u8, _g: u8, _b: u8) {}
        fn dr_setup(&self, _video_format: i32, _width: i32, _height: i32, _redraw_rate: i32) -> i32 {
            0
        }
        fn dr_start(&self) {}
        fn dr_stop(&self) {}
        fn dr_cleanup(&self) {}
        fn open_video_sink(&self) -> Option<Box<dyn VideoSink>> {
            None
        }
        fn ar_init(&self, _audio_config: i32, _sample_rate: i32, _samples_per_frame: i32) -> i32 {
            0
        }
        fn ar_start(&self) {}
        fn ar_stop(&self) {}
        fn ar_cleanup(&self) {}
        fn open_audio_sink(&self, _default_pcm_len: usize) -> Option<Box<dyn AudioSink>> {
            None
        }
    }

    fn make_params(address: &str) -> super::StartParams {
        super::StartParams {
            address: address.to_owned(),
            app_version: "7.1.450.-1".to_owned(),
            rtsp_session_url: None,
            server_codec_modes: 1,
            width: 1280,
            height: 720,
            fps: 60,
            bitrate_kbps: 10_000,
            packet_size: 1024,
            streaming_remotely: 0,
            audio_configuration: 0x0003_02ca,
            supported_video_formats: 1,
            client_refresh_rate_x100: 6000,
            ri_aes_key: [0x11; 16],
            ri_key_id: 1,
            video_capabilities: 0,
            color_space: 0,
            color_range: 0,
        }
    }

    super::stop_connection();

    // 1. Reentrant stop_connection() inside cl_stage_starting must return -4 immediately without deadlocking!
    let reentrant_bridge = Arc::new(ReentrantStopBridge {
        stop_on_stage: true,
        stage_starts: AtomicUsize::new(0),
        stage_failures: AtomicUsize::new(0),
    });
    assert!(register_platform_bridge(reentrant_bridge.clone()));
    let t0 = Instant::now();
    let rc = super::start_connection(make_params("127.0.0.1"));
    assert_eq!(rc, -4, "reentrant stop_connection inside callback must abort cleanly with -4");
    assert!(t0.elapsed() < Duration::from_secs(1));
    assert!(reentrant_bridge.stage_starts.load(Ordering::SeqCst) >= 1);

    // 2. Non-blocking stop_connection() while a background connect thread is stalled in RTSP + immediate reconnect.
    let passive_bridge = Arc::new(ReentrantStopBridge {
        stop_on_stage: false,
        stage_starts: AtomicUsize::new(0),
        stage_failures: AtomicUsize::new(0),
    });
    assert!(register_platform_bridge(passive_bridge.clone()));

    let stalled_rtsp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let stalled_port = stalled_rtsp.local_addr().unwrap().port();
    let (accepted_tx, accepted_rx) = mpsc::channel();
    let hold_flag = Arc::new(AtomicBool::new(true));
    let hold_flag_srv = hold_flag.clone();
    let srv_thread = std::thread::spawn(move || {
        let (sock, _) = stalled_rtsp.accept().unwrap();
        let _ = accepted_tx.send(());
        while hold_flag_srv.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(sock);
    });

    let rtsp_url = format!("rtsp://127.0.0.1:{stalled_port}");
    let mut slow_params = make_params("127.0.0.1");
    slow_params.rtsp_session_url = Some(rtsp_url);
    let bg_connect = std::thread::spawn(move || super::start_connection(slow_params));

    // Wait deterministically until background thread is blocked waiting on RTSP reply.
    accepted_rx.recv_timeout(Duration::from_secs(2)).unwrap();

    // UI thread calls stop_connection(): must NOT block waiting for RTSP timeout!
    let stop_t0 = Instant::now();
    super::stop_connection();
    assert!(
        stop_t0.elapsed() < Duration::from_millis(200),
        "stop_connection blocked UI thread for {:?}",
        stop_t0.elapsed()
    );

    // Immediately re-registering callbacks (C ABI reconnect path) must succeed (`true`)!
    assert!(
        register_platform_bridge(reentrant_bridge.clone()),
        "register_platform_bridge must succeed immediately after stop_connection()"
    );

    // Rapid reconnect must NOT fail with un-staged -2!
    let reconnect_rc = super::start_connection(make_params("127.0.0.1"));
    assert_ne!(
        reconnect_rc, -2,
        "rapid reconnect must never return spurious -2 lifecycle lock failure"
    );

    let bg_rc = bg_connect.join().unwrap();
    assert_eq!(bg_rc, -4, "cancelled background connect must unwind cleanly with -4");
    hold_flag.store(false, Ordering::Release);
    let _ = srv_thread.join();
    super::stop_connection();
}
