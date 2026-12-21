use std::{
    collections::VecDeque,
    io,
    sync::{
        atomic::{AtomicU16, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[cfg(windows)]
struct HighResTimer(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl HighResTimer {
    fn open() -> Option<Self> {
        use windows_sys::Win32::System::Threading::{
            CreateWaitableTimerExW, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS,
        };
        let handle = unsafe {
            CreateWaitableTimerExW(
                std::ptr::null(),
                std::ptr::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS,
            )
        };
        if handle.is_null() {
            None
        } else {
            Some(Self(handle))
        }
    }

    fn wait(&self, duration: Duration) {
        use windows_sys::Win32::System::Threading::{
            SetWaitableTimer, WaitForSingleObject, INFINITE,
        };
        let ticks = (duration.as_nanos() / 100).max(1) as i64;
        unsafe {
            if SetWaitableTimer(self.0, &-ticks, 0, None, std::ptr::null(), 0) != 0 {
                let _ = WaitForSingleObject(self.0, INFINITE);
            }
        }
    }
}

#[cfg(windows)]
impl Drop for HighResTimer {
    fn drop(&mut self) {
        unsafe {
            let _ = windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

const MAX_PENDING: usize = 4;

pub struct FramePacer<T> {
    shared: Arc<Shared<T>>,
    worker: Option<JoinHandle<()>>,
}

struct Shared<T> {
    state: Mutex<Pending<T>>,
    wake: Condvar,
    fps: AtomicU16,
}

struct Pending<T> {
    frames: VecDeque<(Option<i64>, T)>,
    stopped: bool,
}

impl<T: Send + 'static> FramePacer<T> {
    pub fn start(fps: u16, mut present: impl FnMut(T) + Send + 'static) -> io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(Pending {
                frames: VecDeque::with_capacity(MAX_PENDING),
                stopped: false,
            }),
            wake: Condvar::new(),
            fps: AtomicU16::new(fps),
        });
        let inbox = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("PiuLink frame pacing".into())
            .spawn(move || {
                let mut current_fps = fps;
                let mut schedule = Schedule::new(current_fps);
                #[cfg(windows)]
                let high_res = HighResTimer::open();
                let mut state = inbox.state.lock().unwrap();
                loop {
                    if state.stopped {
                        break;
                    }
                    let target_fps = inbox.fps.load(Ordering::Relaxed);
                    if target_fps != current_fps {
                        current_fps = target_fps;
                        schedule.set_fps(current_fps);
                    }
                    let Some((timestamp, _)) = state.frames.front() else {
                        state = inbox.wake.wait(state).unwrap();
                        continue;
                    };
                    let now = Instant::now();
                    let (deadline, late) = schedule.deadline(*timestamp, now);
                    if deadline > now {
                        let wait = deadline - now;
                        #[cfg(windows)]
                        if let Some(ref timer) = high_res {
                            let slice = wait.min(Duration::from_millis(4));
                            drop(state);
                            timer.wait(slice);
                            state = inbox.state.lock().unwrap();
                            continue;
                        }
                        state = inbox.wake.wait_timeout(state, wait).unwrap().0;
                        continue;
                    }
                    if late && state.frames.len() > 1 {
                        let (timestamp, frame) = state.frames.pop_back().unwrap();
                        state.frames.clear();
                        schedule.reset(timestamp, now);
                        drop(state);
                        present(frame);
                    } else {
                        let (_, frame) = state.frames.pop_front().unwrap();
                        drop(state);
                        present(frame);
                    }
                    state = inbox.state.lock().unwrap();
                }
            })?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }

    pub fn set_fps(&self, fps: u16) {
        self.shared.fps.store(fps.clamp(15, 240), Ordering::Relaxed);
        self.shared.wake.notify_one();
    }

    pub fn submit(&self, timestamp: Option<i64>, frame: T) {
        let mut state = self.shared.state.lock().unwrap();
        if state.frames.len() == MAX_PENDING {
            state.frames.pop_front();
        }
        state.frames.push_back((timestamp, frame));
        self.shared.wake.notify_one();
    }
}

impl<T> Drop for FramePacer<T> {
    fn drop(&mut self) {
        {
            let mut state = self.shared.state.lock().unwrap();
            state.stopped = true;
            self.shared.wake.notify_one();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Schedule {
    reference: Option<(i64, Instant)>,
    tolerance: Duration,
}

impl Schedule {
    fn new(fps: u16) -> Self {
        Self {
            reference: None,
            tolerance: Duration::from_secs_f64(2.0 / f64::from(fps.clamp(15, 240))),
        }
    }

    fn set_fps(&mut self, fps: u16) {
        self.tolerance = Duration::from_secs_f64(2.0 / f64::from(fps.clamp(15, 240)));
        self.reference = None;
    }

    fn reset(&mut self, timestamp: Option<i64>, now: Instant) {
        self.reference = timestamp.map(|timestamp| (timestamp, now));
    }

    fn deadline(&mut self, timestamp: Option<i64>, now: Instant) -> (Instant, bool) {
        let deadline =
            self.reference
                .zip(timestamp)
                .and_then(|((reference, started), timestamp)| {
                    let ticks = u64::try_from(timestamp.checked_sub(reference)?).ok()?;
                    started.checked_add(Duration::from_nanos(ticks.checked_mul(100)?))
                });
        if let Some(deadline) = deadline {
            if deadline.saturating_duration_since(now) <= self.tolerance {
                let late = now.saturating_duration_since(deadline) > self.tolerance;
                if late {
                    self.reset(timestamp, now);
                }
                return (deadline, late);
            }
        }
        self.reset(timestamp, now);
        (now, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_packet_timestamps_and_recovers_after_a_pause_or_clock_change() {
        let mut schedule = Schedule::new(60);
        let started = Instant::now();
        assert_eq!(schedule.deadline(Some(200_000), started), (started, false));
        let arrival = started + Duration::from_millis(5);
        assert_eq!(
            schedule.deadline(Some(360_000), arrival),
            (started + Duration::from_millis(16), false)
        );
        let late = started + Duration::from_millis(100);
        assert_eq!(
            schedule.deadline(Some(520_000), late),
            (started + Duration::from_millis(32), true)
        );
        assert_eq!(
            schedule.deadline(Some(680_000), late),
            (late + Duration::from_millis(16), false)
        );
        assert_eq!(schedule.deadline(Some(50_000), late), (late, false));
        assert_eq!(schedule.deadline(Some(500_000_000), late), (late, false));
    }
}
