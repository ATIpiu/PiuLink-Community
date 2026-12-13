use std::{ffi::c_void, ptr, slice};
use windows::{core::Interface, Win32::Media::Audio::*};
use windows_sys::Win32::{
    Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::WaitForSingleObjectEx,
};

pub(crate) const OK: i32 = 0;
const REINIT: i32 = 1;
pub(crate) const TIMEOUT: i32 = 2;
const ERROR: i32 = 4;

pub(crate) fn buffer_capacity(device_frames: usize, packet_frames: usize, channels: usize) -> usize {
    device_frames.max(packet_frames) * 2 * channels
}

#[repr(C)]
pub struct Capture<'a> {
    client: *mut c_void,
    event: *mut c_void,
    channels: u32,
    timeout: u32,
    continuous: bool,
    buffer: *mut f32,
    capacity: usize,
    used: &'a mut usize,
    ctx: *mut c_void,
    changed: extern "C" fn(*mut c_void) -> bool,
    report: extern "C" fn(u32),
}

fn status(hr: i32) -> i32 {
    if hr == AUDCLNT_E_DEVICE_INVALIDATED.0 {
        REINIT
    } else {
        ERROR
    }
}

pub(crate) unsafe fn drain(
    client: &IAudioCaptureClient,
    channels: u32,
    buffer: &mut [f32],
    used: &mut usize,
    mut report: impl FnMut(u32),
) -> i32 {
    loop {
        match client.GetNextPacketSize() {
            Ok(0) => return OK,
            Err(e) => return status(e.code().0),
            _ => (),
        }
        let (mut raw, mut frames, mut flags) = (ptr::null_mut(), 0, 0);
        let hr = (client.vtable().GetBuffer)(
            client.as_raw(),
            &mut raw,
            &mut frames,
            &mut flags,
            ptr::null_mut(),
            ptr::null_mut(),
        );
        if hr == AUDCLNT_S_BUFFER_EMPTY {
            return OK;
        }
        if hr.is_err() {
            return status(hr.0);
        }
        let total = frames as usize * channels as usize;
        let count = total.min(buffer.len() - *used);
        if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
            report(1);
        }
        if count < total {
            report(2);
        }
        let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
        let valid = silent || count == 0 || !raw.is_null();
        if valid && count != 0 {
            let target = buffer.as_mut_ptr().add(*used);
            if silent {
                ptr::write_bytes(target, 0, count);
            } else {
                ptr::copy_nonoverlapping(raw.cast::<f32>(), target, count);
            }
            *used += count;
        }
        if let Err(e) = client.ReleaseBuffer(frames) {
            return status(e.code().0);
        }
        if !valid {
            return ERROR;
        }
    }
}

// The RTP sender owns the clock. Consume ready WASAPI packets without making
// a silent or stalled endpoint block the sender. Avoid zero-padding partial
// live waveforms (which creates audible periodic clicks when the 5 ms RTP
// pacer outruns the 10 ms WASAPI loopback cadence): wait briefly or hold a
// partial frame for one tick, and smoothly fade out if playback truly stops.
pub(crate) fn read_frame(
    input: &IAudioCaptureClient,
    event: *mut c_void,
    channels: u32,
    buffer: &mut [f32],
    used: &mut usize,
    stale_partial: &mut u8,
    frame: &mut [f32],
    continuous: bool,
    mut report: impl FnMut(u32),
) -> i32 {
    if !(1..=8).contains(&channels) || *used > buffer.len() || frame.len() > buffer.len() {
        return ERROR;
    }
    if *used < frame.len() {
        // Clear any pending event signal, then unconditionally drain queued
        // WASAPI packets so coalesced loopback events are never missed.
        let wait = unsafe { WaitForSingleObjectEx(event, 0, 0) };
        if wait != WAIT_OBJECT_0 && wait != WAIT_TIMEOUT {
            return ERROR;
        }
        let status = unsafe { drain(input, channels, buffer, used, &mut report) };
        if status != OK {
            return status;
        }
        // If we have a partial live frame, wait briefly (2 ms) for the next
        // WASAPI packet to complete it instead of cutting the waveform.
        if continuous && *used > 0 && *used < frame.len() {
            match unsafe { WaitForSingleObjectEx(event, 2, 0) } {
                WAIT_OBJECT_0 | WAIT_TIMEOUT => {
                    let status = unsafe { drain(input, channels, buffer, used, &mut report) };
                    if status != OK {
                        return status;
                    }
                }
                _ => return ERROR,
            }
        }
    }
    if *used >= frame.len() {
        *stale_partial = 0;
        let n = frame.len();
        frame.copy_from_slice(&buffer[..n]);
        buffer.copy_within(n..*used, 0);
        *used -= n;
        return OK;
    }
    if !continuous {
        return TIMEOUT;
    }
    if *used == 0 {
        *stale_partial = 0;
        frame.fill(0.);
        return OK;
    }
    // Hold partial samples for one tick so the next 5 ms cycle can emit a
    // full contiguous frame without hard zero-padding clicks.
    *stale_partial = stale_partial.saturating_add(1);
    if *stale_partial < 2 {
        return TIMEOUT;
    }
    // Playback actually stopped mid-packet: smoothly fade out the remaining
    // tail to avoid a DC pop, then pad with silence.
    let n = *used;
    frame[..n].copy_from_slice(&buffer[..n]);
    fade_out_tail(&mut frame[..n], channels as usize);
    frame[n..].fill(0.);
    *used = 0;
    *stale_partial = 0;
    OK
}

pub(crate) fn fade_out_tail(samples: &mut [f32], channels: usize) {
    if channels == 0 || samples.len() < channels {
        return;
    }
    let total_frames = samples.len() / channels;
    let ramp_frames = total_frames.min(16);
    let start_frame = total_frames - ramp_frames;
    for i in 0..ramp_frames {
        let gain = (ramp_frames - 1 - i) as f32 / ramp_frames as f32;
        let base = (start_frame + i) * channels;
        for ch in 0..channels {
            samples[base + ch] *= gain;
        }
    }
}
#[no_mangle]
pub unsafe extern "C" fn pl_wasapi_sample(
    cap: &mut Capture,
    output: *mut f32,
    samples: usize,
) -> i32 {
    if cap.buffer.is_null()
        || output.is_null()
        || samples > cap.capacity
        || *cap.used > cap.capacity
        || !(1..=8).contains(&cap.channels)
    {
        return ERROR;
    }
    let raw = cap.client;
    let Some(client) = IAudioCaptureClient::from_raw_borrowed(&raw) else {
        return ERROR;
    };
    while *cap.used < samples {
        if (cap.changed)(cap.ctx) {
            return REINIT;
        }
        match WaitForSingleObjectEx(cap.event, cap.timeout, 0) {
            WAIT_OBJECT_0 => {
                let code = drain(
                    client,
                    cap.channels,
                    slice::from_raw_parts_mut(cap.buffer, cap.capacity),
                    cap.used,
                    |event| (cap.report)(event),
                );
                if code != OK {
                    return code;
                }
            }
            WAIT_TIMEOUT if cap.continuous => {
                // Preserve any device samples already collected for this output frame.
                slice::from_raw_parts_mut(cap.buffer.add(*cap.used), samples - *cap.used).fill(0.);
                *cap.used = samples;
            }
            WAIT_TIMEOUT => return TIMEOUT,
            _ => return ERROR,
        }
    }
    ptr::copy_nonoverlapping(cap.buffer, output, samples);
    *cap.used -= samples;
    ptr::copy(cap.buffer.add(samples), cap.buffer, *cap.used);
    OK
}
