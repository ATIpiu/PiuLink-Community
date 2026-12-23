use std::{
    io,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

use crate::{
    control::{ControlStream, IncomingControl},
    live_bitrate::LiveBitrate,
    platform,
};

use super::{
    input::utf8_input_packet,
    state::{wait_until_started, CommandReceiver, SharedTelemetry, StartState},
    SessionCommand,
};

pub(super) trait ControlCommandSink {
    fn send_input(&mut self, body: &[u8], channel: u8, reliable: bool) -> io::Result<()>;
    fn send_piulink_control(&mut self, op: i32, val: i32) -> io::Result<()>;
    fn request_idr(&mut self) -> io::Result<()>;
}

impl ControlCommandSink for ControlStream {
    fn send_input(&mut self, body: &[u8], channel: u8, reliable: bool) -> io::Result<()> {
        ControlStream::send_input(self, body, channel, reliable)
    }

    fn send_piulink_control(&mut self, op: i32, val: i32) -> io::Result<()> {
        ControlStream::send_piulink_control(self, op, val)
    }

    fn request_idr(&mut self) -> io::Result<()> {
        ControlStream::request_idr(self)
    }
}

fn is_fatal_control_send_error(err: &io::Error) -> bool {
    !matches!(
        err.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn drain_control_commands<C: ControlCommandSink>(
    control: &mut C,
    cmd_rx: &CommandReceiver,
    pending_cmd: &mut Option<SessionCommand>,
    sending_text: &mut Option<(String, usize)>,
    manual_op1_seen: &mut bool,
    manual_op2_inflight: &mut usize,
    idr_req_sent: &AtomicU64,
    idr_req_failed: &AtomicU64,
) -> (bool, bool) {
    let mut flushed = false;
    let mut send_fatal = false;
    for _ in 0..128 {
        if let Some((text, cursor)) = sending_text.as_mut() {
            let prev_cursor = *cursor;
            let packet = utf8_input_packet(text, cursor);
            if let Err(err) = control.send_input(&packet, 6, true) {
                *cursor = prev_cursor;
                if is_fatal_control_send_error(&err) {
                    send_fatal = true;
                }
                break;
            }
            flushed = true;
            if *cursor == text.len() {
                *sending_text = None;
            }
            continue;
        }
        let Some(cmd) = pending_cmd.take().or_else(|| cmd_rx.receiver.try_recv().ok()) else {
            break;
        };
        cmd_rx.pending.fetch_sub(1, Ordering::Relaxed);
        let send_res = match &cmd {
            SessionCommand::Utf8Text(text) => {
                *sending_text = Some((text.clone(), 0));
                Ok(())
            }
            SessionCommand::Input {
                bytes,
                channel,
                reliable,
            } => {
                flushed = true;
                control.send_input(bytes, *channel, *reliable)
            }
            SessionCommand::PiuLink { op, value } => {
                flushed = true;
                let res = control.send_piulink_control(*op, *value);
                if res.is_ok() {
                    if *op == 1 {
                        *manual_op1_seen = true;
                    } else if *op == 2 && *value != 2 {
                        *manual_op2_inflight = manual_op2_inflight.saturating_add(1);
                    }
                }
                res
            }
            SessionCommand::RequestIdr => {
                flushed = true;
                let res = control.request_idr();
                if res.is_ok() {
                    idr_req_sent.fetch_add(1, Ordering::Relaxed);
                } else {
                    idr_req_failed.fetch_add(1, Ordering::Relaxed);
                }
                res
            }
        };
        if let Err(err) = send_res {
            if is_fatal_control_send_error(&err) {
                send_fatal = true;
                break;
            }
            *pending_cmd = Some(cmd);
            cmd_rx.pending.fetch_add(1, Ordering::Relaxed);
            break;
        }
    }
    (flushed, send_fatal)
}

const IDLE_POLL_FAST: Duration = Duration::from_micros(250);
const IDLE_POLL_MID: Duration = Duration::from_millis(1);
const IDLE_POLL_MAX: Duration = Duration::from_millis(4);

fn adaptive_idle_poll(idle_streak: u32) -> Duration {
    if idle_streak < 8 {
        IDLE_POLL_FAST
    } else if idle_streak < 24 {
        IDLE_POLL_MID
    } else {
        IDLE_POLL_MAX
    }
}

pub(super) fn run_control_loop(
    control: &mut ControlStream,
    cmd_rx: CommandReceiver,
    stopped: Arc<AtomicBool>,
    telemetry: Arc<SharedTelemetry>,
    terminated: Arc<AtomicBool>,
    start_gate: Arc<(Mutex<StartState>, std::sync::Condvar)>,
    mut live_bitrate: Option<LiveBitrate>,
) {
    let mut last_rtt_update = Instant::now();
    let started = last_rtt_update;
    let mut pending_cmd: Option<SessionCommand> = None;
    let mut sending_text: Option<(String, usize)> = None;
    let mut manual_op1_seen = false;
    let mut manual_op2_inflight = 0usize;
    let mut idle_streak: u32 = 0;
    while !stopped.load(Ordering::Acquire) {
        let seen = telemetry.video_frames_seen.load(Ordering::Relaxed);
        let decoded = telemetry.video_frames_decoded.load(Ordering::Acquire);
        if decoded > 0 {
            control.mark_video_decoded();
        }
        control.observe_video(
            (seen > 0).then_some(seen),
            (decoded > 0).then_some(decoded),
        );

        let (flushed, send_fatal) = drain_control_commands(
            control,
            &cmd_rx,
            &mut pending_cmd,
            &mut sending_text,
            &mut manual_op1_seen,
            &mut manual_op2_inflight,
            &telemetry.idr_req_sent,
            &telemetry.idr_req_failed,
        );
        if flushed {
            control.flush();
        }

        let mut remote_terminated = if send_fatal { Some(-1) } else { None };
        let mut had_incoming = false;
        if remote_terminated.is_none()
            && control
                .service(|ev| {
                    had_incoming = true;
                    match ev {
                    IncomingControl::Rumble {
                        controller,
                        low,
                        high,
                    } => platform::cl_rumble(controller, low, high),
                    IncomingControl::RumbleTriggers {
                        controller,
                        left,
                        right,
                    } => platform::cl_rumble_triggers(controller, left, right),
                    IncomingControl::MotionState {
                        controller,
                        motion_type,
                        rate_hz,
                    } => platform::cl_set_motion_event_state(controller, motion_type, rate_hz),
                    IncomingControl::ControllerLed {
                        controller,
                        r,
                        g,
                        b,
                    } => platform::cl_set_controller_led(controller, r, g, b),
                    IncomingControl::HdrMode { enabled, metadata } => {
                        platform::cl_set_hdr_mode(enabled, metadata.as_ref().map(|m| &m[..]));
                    }
                    IncomingControl::PiuLinkAck { op, value } => {
                        if op == 2 && manual_op2_inflight > 0 && (0..=2).contains(&value) {
                            manual_op2_inflight -= 1;
                        } else if let Some(rate) = &mut live_bitrate {
                            if op == 1 && !rate.is_pending(1) && manual_op1_seen {
                                rate.note_manual_set(value);
                            } else {
                                rate.acknowledge(op as i32, value);
                            }
                        }
                        if let Some(slot) = telemetry.piulink_acks.get(op as usize) {
                            slot.store(value, Ordering::Release);
                        }
                    }
                    IncomingControl::Terminated(code) => {
                        remote_terminated = Some(code);
                    }
                    }
                })
                .is_err()
        {
            remote_terminated = Some(-1);
        }

        if let Some(code) = remote_terminated {
            if wait_until_started(&start_gate)
                && !stopped.load(Ordering::Acquire)
                && terminated
                    .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
            {
                platform::cl_connection_terminated_async(code);
            }
            return;
        }

        if last_rtt_update.elapsed() >= Duration::from_millis(200) {
            if let Some((rtt, var)) = control.rtt_info() {
                let packed = (u64::from(rtt) << 32) | u64::from(var);
                telemetry.rtt_packed.store(packed, Ordering::Relaxed);
            }
            last_rtt_update = Instant::now();
        }

        let mut bitrate_sent = false;
        if seen > 0 || decoded > 0 {
            if let Some(rate) = &mut live_bitrate {
                let sample = telemetry.bitrate_sample.as_ref()
                    .and_then(|sample| sample.lock().ok()?.take());
                let rtt = (telemetry.rtt_packed.load(Ordering::Relaxed) >> 32) as i32;
                if let Some((op, value)) =
                    rate.poll(started.elapsed().as_millis() as i64, sample, rtt.max(0))
                {
                    match control.send_piulink_control(op, value) {
                        Ok(()) => {
                            bitrate_sent = true;
                            control.flush();
                        }
                        Err(err) => {
                            rate.cancel_pending();
                            if is_fatal_control_send_error(&err) {
                                if wait_until_started(&start_gate)
                                    && !stopped.load(Ordering::Acquire)
                                    && terminated
                                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                                        .is_ok()
                                {
                                    platform::cl_connection_terminated_async(-1);
                                }
                                return;
                            }
                        }
                    }
                }
            }
        }

        if sending_text.is_some() {
            idle_streak = 0;
            continue;
        }
        if flushed || had_incoming || bitrate_sent {
            idle_streak = 0;
        } else {
            idle_streak = idle_streak.saturating_add(1);
        }
        if pending_cmd.is_some() {
            std::thread::sleep(adaptive_idle_poll(idle_streak));
        } else {
            match cmd_rx
                .receiver
                .recv_timeout(adaptive_idle_poll(idle_streak))
            {
                Ok(cmd) => {
                    idle_streak = 0;
                    pending_cmd = Some(cmd);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    }
}
