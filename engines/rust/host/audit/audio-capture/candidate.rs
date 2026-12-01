mod wasapi;
use std::{ffi::c_void, slice};
use windows::{core::Interface, Win32::Media::Audio::IAudioCaptureClient};

#[no_mangle]
pub extern "C" fn audit_capacity(device: usize, packet: usize, channels: usize) -> usize {
    wasapi::buffer_capacity(device, packet, channels)
}

#[repr(C)]
pub struct Fixture {
    client: *mut c_void,
    event: *mut c_void,
    channels: u32,
    timeout: u32,
    continuous: bool,
    buffer: *mut f32,
    capacity: usize,
    used: *mut usize,
    ctx: *mut c_void,
    changed: extern "C" fn(*mut c_void) -> bool,
    report: extern "C" fn(u32),
}

#[no_mangle]
pub unsafe extern "C" fn audit_frame(f: &mut Fixture, output: *mut f32, length: usize) -> i32 {
    wasapi::read_frame(
        IAudioCaptureClient::from_raw_borrowed(&f.client).unwrap(),
        f.event,
        f.channels,
        slice::from_raw_parts_mut(f.buffer, f.capacity),
        &mut *f.used,
        slice::from_raw_parts_mut(output, length),
        f.continuous,
        |event| (f.report)(event),
    )
}
