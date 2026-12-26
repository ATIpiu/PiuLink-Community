use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
    sync::Arc,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{
        CreateEventW, CreateWaitableTimerExW, SetEvent, SetWaitableTimer, WaitForMultipleObjects,
        WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS,
    },
};

#[allow(dead_code)]
#[derive(Clone)]
pub struct WakeEvent(Arc<OwnedHandle>);

#[allow(dead_code)]
impl WakeEvent {
    pub fn open() -> io::Result<Self> {
        let handle = unsafe { CreateEventW(ptr::null(), 0, 0, ptr::null()) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(Arc::new(unsafe { OwnedHandle::from_raw_handle(handle) })))
    }

    pub fn signal(&self) {
        unsafe {
            let _ = SetEvent(self.0.as_raw_handle());
        }
    }

    pub fn handle(&self) -> &OwnedHandle {
        &self.0
    }
}

#[link(name = "winmm")]
extern "system" {
    fn timeBeginPeriod(uPeriod: u32) -> u32;
    fn timeEndPeriod(uPeriod: u32) -> u32;
}

pub struct Timer {
    handle: OwnedHandle,
    winmm_1ms: bool,
}

impl Drop for Timer {
    fn drop(&mut self) {
        if self.winmm_1ms {
            unsafe {
                let _ = timeEndPeriod(1);
            }
        }
    }
}

const MAX_TIMER_WAIT: Duration = Duration::from_secs(5);

fn bounded_wait(remaining: Duration) -> Option<Duration> {
    (remaining <= MAX_TIMER_WAIT).then_some(remaining)
}

impl Timer {
    pub fn open() -> io::Result<Self> {
        for flags in [CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, 0] {
            let handle = unsafe {
                CreateWaitableTimerExW(ptr::null(), ptr::null(), flags, TIMER_ALL_ACCESS)
            };
            if !handle.is_null() {
                let winmm_1ms = flags == 0 && unsafe { timeBeginPeriod(1) } == 0;
                return Ok(Self {
                    handle: unsafe { OwnedHandle::from_raw_handle(handle) },
                    winmm_1ms,
                });
            }
        }
        Err(io::Error::last_os_error())
    }

    fn arm(&self, deadline: Instant) -> io::Result<bool> {
        let Some(remaining) = bounded_wait(deadline.saturating_duration_since(Instant::now()))
        else {
            eprintln!("Windows timer: ignoring an unexpectedly long wait (>5s)");
            return Ok(false);
        };
        let ticks = (remaining.as_nanos() / 100) as i64;
        if ticks == 0 {
            return Ok(false);
        }
        if unsafe { SetWaitableTimer(self.handle.as_raw_handle(), &-ticks, 0, None, ptr::null(), 0) }
            == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(true)
    }

    pub fn wait_until(&self, deadline: Instant) -> io::Result<()> {
        if self.arm(deadline)?
            && unsafe { WaitForSingleObject(self.handle.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn event_before(&self, event: &OwnedHandle, deadline: Instant) -> io::Result<bool> {
        if !self.arm(deadline)? {
            return Ok(false);
        }
        // Give the deadline priority when both objects are already signaled.
        let handles = [self.handle.as_raw_handle(), event.as_raw_handle()];
        match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) } {
            WAIT_OBJECT_0 => Ok(false),
            wait if wait == WAIT_OBJECT_0 + 1 => Ok(true),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_wait_keeps_the_five_second_limit_and_instant_deadlines() {
        assert_eq!(bounded_wait(Duration::ZERO), Some(Duration::ZERO));
        assert_eq!(bounded_wait(MAX_TIMER_WAIT), Some(MAX_TIMER_WAIT));
        assert_eq!(bounded_wait(MAX_TIMER_WAIT + Duration::from_nanos(1)), None);
        let past = Instant::now() - Duration::from_nanos(1);
        assert_eq!(
            bounded_wait(past.saturating_duration_since(Instant::now())),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn real_waitable_timer_returns_without_waiting_on_overlong_deadline() {
        let timer = Timer::open().unwrap();
        let started = Instant::now();
        timer
            .wait_until(started + MAX_TIMER_WAIT + Duration::from_secs(1))
            .unwrap();
        assert!(started.elapsed() < Duration::from_millis(100));
    }

    #[test]
    fn real_waitable_timer_wakes_for_a_short_valid_deadline() {
        let timer = Timer::open().unwrap();
        let started = Instant::now();
        timer
            .wait_until(started + Duration::from_millis(2))
            .unwrap();
        assert!((Duration::from_millis(1)..Duration::from_millis(500)).contains(&started.elapsed()));
    }

    #[test]
    fn wake_event_interrupts_timer_wait_immediately() {
        let timer = Timer::open().unwrap();
        let wake = WakeEvent::open().unwrap();
        let signaler = wake.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(5));
            signaler.signal();
        });
        let started = Instant::now();
        let woken = timer
            .event_before(wake.handle(), started + Duration::from_millis(500))
            .unwrap();
        handle.join().unwrap();
        assert!(woken, "expected WakeEvent to interrupt timer wait");
        assert!(
            started.elapsed() < Duration::from_millis(150),
            "WakeEvent took too long: {:?}",
            started.elapsed()
        );
    }
}
