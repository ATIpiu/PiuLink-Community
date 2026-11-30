use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr,
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{
        CreateWaitableTimerExW, SetWaitableTimer, WaitForMultipleObjects, WaitForSingleObject,
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, INFINITE, TIMER_ALL_ACCESS,
    },
};

pub struct Timer(OwnedHandle);

impl Timer {
    pub fn open() -> io::Result<Self> {
        for flags in [CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, 0] {
            let handle = unsafe {
                CreateWaitableTimerExW(ptr::null(), ptr::null(), flags, TIMER_ALL_ACCESS)
            };
            if !handle.is_null() {
                return Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }));
            }
        }
        Err(io::Error::last_os_error())
    }

    fn arm(&self, deadline: Instant) -> io::Result<bool> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let ticks = i64::try_from(remaining.as_nanos() / 100).unwrap_or(i64::MAX);
        if ticks == 0 {
            return Ok(false);
        }
        if unsafe { SetWaitableTimer(self.0.as_raw_handle(), &-ticks, 0, None, ptr::null(), 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(true)
    }

    pub fn wait_until(&self, deadline: Instant) -> io::Result<()> {
        if self.arm(deadline)?
            && unsafe { WaitForSingleObject(self.0.as_raw_handle(), INFINITE) } != WAIT_OBJECT_0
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
        let handles = [self.0.as_raw_handle(), event.as_raw_handle()];
        match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) } {
            WAIT_OBJECT_0 => Ok(false),
            wait if wait == WAIT_OBJECT_0 + 1 => Ok(true),
            _ => Err(io::Error::last_os_error()),
        }
    }
}
