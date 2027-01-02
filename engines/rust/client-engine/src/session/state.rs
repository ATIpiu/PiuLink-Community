use std::{
    sync::{
        atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::JoinHandle,
};

use piulink_wire::pointer;

use crate::live_bitrate::VideoRateSample;

use super::SessionCommand;

// Motion and telemetry share a backlog limit. A key or mouse-button transition must
// keep its FIFO position even when high-frequency motion has filled that budget.
#[derive(Clone)]
pub(super) struct CommandSender {
    pub(super) sender: mpsc::Sender<SessionCommand>,
    pub(super) pending: Arc<std::sync::atomic::AtomicUsize>,
}

pub(super) struct CommandReceiver {
    pub(super) receiver: mpsc::Receiver<SessionCommand>,
    pub(super) pending: Arc<std::sync::atomic::AtomicUsize>,
}

impl CommandSender {
    pub(super) fn channel() -> (Self, CommandReceiver) {
        let (sender, receiver) = mpsc::channel();
        let pending = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        (Self { sender, pending: pending.clone() }, CommandReceiver { receiver, pending })
    }

    pub(super) fn try_send(&self, cmd: SessionCommand) -> Result<(), ()> {
        self.enqueue(cmd, false)
    }

    pub(super) fn enqueue(&self, cmd: SessionCommand, transition: bool) -> Result<(), ()> {
        let queued = self.pending.fetch_add(1, Ordering::Relaxed);
        if (!transition && queued >= 512) || self.sender.send(cmd).is_err() {
            self.pending.fetch_sub(1, Ordering::Relaxed);
            return Err(());
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct VideoFrameProgress {
    pub(super) last_seen: Option<u32>,
    pub(super) last_assembled: Option<u32>,
    pub(super) observed: u64,
    pub(super) assembled: u64,
}

impl VideoFrameProgress {
    pub(super) fn update(&mut self, seen: u32, assembled: Option<u32>) -> bool {
        let delta = self.last_seen.map_or(1, |previous| seen.wrapping_sub(previous));
        let advanced = (1..(1 << 31)).contains(&delta);
        if advanced {
            self.observed += u64::from(delta);
            self.last_seen = Some(seen);
        }
        let completed = assembled.is_some() && self.last_assembled != assembled;
        if completed {
            self.last_assembled = assembled;
            self.assembled += 1;
        }
        advanced || completed
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StartState {
    Pending,
    Started,
    Aborted,
}

pub(super) fn wait_until_started(
    gate: &(std::sync::Mutex<StartState>, std::sync::Condvar),
) -> bool {
    let Ok(mut state) = gate.0.lock() else {
        return false;
    };
    while *state == StartState::Pending {
        let Ok(next) = gate.1.wait(state) else {
            return false;
        };
        state = next;
    }
    *state == StartState::Started
}

pub(super) struct SharedTelemetry {
    pub(super) video_progress: Mutex<Option<(u64, u64)>>,
    pub(super) rtt_packed: AtomicU64,
    pub(super) piulink_acks: [AtomicI32; 8],
    pub(super) video_frames_seen: AtomicU32,
    pub(super) video_frames_decoded: AtomicU32,
    pub(super) decode_needs_idr: AtomicBool,
    pub(super) idr_req_sent: AtomicU64,
    pub(super) idr_req_failed: AtomicU64,
    pub(super) decode_q_consumer_drops: AtomicU64,
    pub(super) bitrate_sample: Option<Mutex<Option<VideoRateSample>>>,
    pub(super) sunshine: bool,
    pub(super) modern_gen5: bool,
    pub(super) feature_flags: u32,
    pub(super) pen_buttons: Mutex<u8>,
    pub(super) pad_state: Mutex<[(u16, u32, bool); 16]>,
    pub(super) absolute_pointer: Mutex<AbsolutePointer>,
}

pub(super) enum AbsolutePointerInput {
    Position([i16; 2]),
    Delta([i16; 2]),
}

pub(super) struct AbsolutePointer([f64; 2]);

impl Default for AbsolutePointer {
    fn default() -> Self {
        Self([0.5; 2])
    }
}

impl AbsolutePointer {
    pub(super) fn packet(
        &mut self,
        input: AbsolutePointerInput,
        reference: [i16; 2],
    ) -> Option<[u8; 18]> {
        if reference.iter().any(|&dimension| dimension < 2) {
            return None;
        }
        let span = reference.map(|dimension| i32::from(dimension) - 1);
        let position = match input {
            AbsolutePointerInput::Position(position) => {
                [0, 1].map(|axis| i32::from(position[axis]).clamp(0, span[axis]))
            }
            AbsolutePointerInput::Delta(delta) => [0, 1].map(|axis| {
                let previous = (self.0[axis] * f64::from(span[axis])).round() as i32;
                (previous + i32::from(delta[axis])).clamp(0, span[axis])
            }),
        };
        self.0 = [0, 1].map(|axis| {
            f64::from(position[axis].clamp(0, span[axis])) / f64::from(span[axis])
        });
        let mut packet = [0; 18];
        pointer::pl_pointer_absolute(
            &mut packet,
            position[0],
            position[1],
            i32::from(reference[0]),
            i32::from(reference[1]),
        );
        Some(packet)
    }
}

pub(super) struct ActiveSession {
    pub(super) stopped: Arc<AtomicBool>,
    pub(super) start_gate: Arc<(Mutex<StartState>, std::sync::Condvar)>,
    pub(super) cmd_tx: CommandSender,
    pub(super) telemetry: Arc<SharedTelemetry>,
    pub(super) control_thread: Option<JoinHandle<()>>,
    pub(super) video_thread: Option<JoinHandle<()>>,
    pub(super) audio_thread: Option<JoinHandle<()>>,
}

#[cfg(unix)]
pub(super) fn monotonic_millis() -> i64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    if rc == 0 {
        (ts.tv_sec as i64)
            .saturating_mul(1000)
            .saturating_add((ts.tv_nsec as i64) / 1_000_000)
    } else {
        0
    }
}

#[cfg(not(unix))]
pub(super) fn monotonic_millis() -> i64 {
    use std::sync::OnceLock;
    use std::time::Instant;

    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as i64
}
