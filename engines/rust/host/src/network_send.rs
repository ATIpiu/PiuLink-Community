use anyhow::{ensure, Context, Result};
use std::{
    io,
    net::{IpAddr, SocketAddr, UdpSocket},
    ptr, thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
    System::Threading::*,
};

pub struct Timer(HANDLE);
impl Timer {
    pub fn open() -> io::Result<Self> {
        for flags in [CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, 0] {
            let h = unsafe {
                CreateWaitableTimerExW(ptr::null(), ptr::null(), flags, TIMER_ALL_ACCESS)
            };
            if !h.is_null() {
                return Ok(Self(h));
            }
        }
        Err(io::Error::last_os_error())
    }
    pub fn wait_until(&self, when: Instant) -> io::Result<()> {
        let Some(remaining) = when.checked_duration_since(Instant::now()) else {
            return Ok(());
        };
        let ticks = i64::try_from(remaining.as_nanos() / 100).unwrap_or(i64::MAX);
        if ticks == 0 {
            return Ok(());
        }
        let relative = -ticks;
        if unsafe { SetWaitableTimer(self.0, &relative, 0, None, ptr::null(), 0) } == 0
            || unsafe { WaitForSingleObject(self.0, INFINITE) } != WAIT_OBJECT_0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
impl Drop for Timer {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub fn send(
    socket: &UdpSocket,
    source: IpAddr,
    target: SocketAddr,
    packets: &[Vec<u8>],
) -> Result<()> {
    if let (IpAddr::V4(src), SocketAddr::V4(dst)) = (source, target) {
        if crate::udp::send_ipv4(socket, dst, src, packets) {
            return Ok(());
        }
    }
    // If the adapter rejects segmented sends, preserve the sealed bytes and sequence.
    for packet in packets {
        let deadline = Instant::now() + Duration::from_millis(50);
        loop {
            match socket.send_to(packet, target) {
                Ok(n) => {
                    ensure!(n == packet.len(), "incomplete video datagram");
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(1))
                }
                Err(e) => return Err(e).context("sending video datagram"),
            }
        }
    }
    Ok(())
}
