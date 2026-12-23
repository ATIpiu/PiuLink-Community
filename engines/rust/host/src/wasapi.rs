use std::{
    ffi::c_void,
    ptr, slice,
    time::{Duration, Instant},
};
use windows::{core::Interface, Win32::Media::Audio::*};
use windows_sys::Win32::{
    Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::WaitForSingleObjectEx,
};

pub(crate) const OK: i32 = 0;
const REINIT: i32 = 1;
pub(crate) const TIMEOUT: i32 = 2;
const ERROR: i32 = 4;

pub(crate) const REPORT_DISCONTINUITY: u32 = 1;
pub(crate) const REPORT_OVERFLOW: u32 = 2;
pub(crate) const REPORT_ZERO_FILL: u32 = 3;
pub(crate) const REPORT_STALE_PARTIAL_FADE: u32 = 4;
pub(crate) const REPORT_TIMEOUT_SKIP: u32 = 5;

const BRIEF_WAIT_MS: u64 = 4;
const RECENT_ACTIVE_TICKS: u8 = 4;
const STALE_PARTIAL_LIMIT: u8 = 2;
/// Hold ~15 ms (3 × 5 ms frames) before releasing audio after open/underrun so
/// shared-mode 10 ms WASAPI loopback packets never beat against 5 ms pacing.
const PREFILL_FRAME_MULT: usize = 3;

#[derive(Default)]
pub(crate) struct ReadState {
    pub(crate) stale_partial: u8,
    pub(crate) recent_active_ticks: u8,
    pub(crate) primed: bool,
}

pub(crate) fn buffer_capacity(device_frames: usize, packet_frames: usize, channels: usize) -> usize {
    device_frames.max(packet_frames) * 8 * channels
}

/// Appends incoming WASAPI samples into the ring buffer, dropping the *oldest*
/// buffered samples on overflow so the newest audio is always preserved.
/// Returns `true` if an overflow occurred.
pub(crate) fn append_samples(
    buffer: &mut [f32],
    used: &mut usize,
    src: Option<&[f32]>,
    total: usize,
    channels: usize,
) -> bool {
    if total == 0 || buffer.is_empty() {
        return false;
    }
    let align = channels.max(1);
    if *used + total <= buffer.len() {
        let dst = &mut buffer[*used..*used + total];
        match src {
            Some(samples) => dst.copy_from_slice(&samples[..total]),
            None => dst.fill(0.),
        }
        *used += total;
        return false;
    }
    if total >= buffer.len() {
        let keep = buffer.len() - (buffer.len() % align);
        if keep > 0 {
            let skip = total - keep;
            match src {
                Some(samples) => buffer[..keep].copy_from_slice(&samples[skip..total]),
                None => buffer[..keep].fill(0.),
            }
        }
        *used = keep;
        return true;
    }
    let excess = (*used + total) - buffer.len();
    let drop_samples = ((excess + align - 1) / align * align).min(*used);
    buffer.copy_within(drop_samples..*used, 0);
    *used -= drop_samples;
    let dst = &mut buffer[*used..*used + total];
    match src {
        Some(samples) => dst.copy_from_slice(&samples[..total]),
        None => dst.fill(0.),
    }
    *used += total;
    true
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
        let Some(total) = (frames as usize).checked_mul(channels as usize) else {
            let _ = client.ReleaseBuffer(frames);
            return ERROR;
        };
        if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
            report(REPORT_DISCONTINUITY);
        }
        let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
        let valid = silent || total == 0 || !raw.is_null();
        if valid && total != 0 {
            let mut unaligned_scratch;
            let src = if silent {
                None
            } else if (raw as usize) % std::mem::align_of::<f32>() == 0 {
                Some(slice::from_raw_parts(raw.cast::<f32>(), total))
            } else {
                unaligned_scratch = Vec::with_capacity(total);
                let base = raw.cast::<f32>();
                for i in 0..total {
                    unaligned_scratch.push(ptr::read_unaligned(base.add(i)));
                }
                Some(unaligned_scratch.as_slice())
            };
            if append_samples(buffer, used, src, total, channels as usize) {
                report(REPORT_OVERFLOW);
            }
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
// a silent or stalled endpoint block the sender. Avoid 0ms silence injection
// when audio is active (or recently active) by waiting briefly on the WASAPI
// event, and avoid unnecessary RTP tick skips or harsh fade-outs on minor
// partial-frame boundary jitter.
pub(crate) fn read_frame(
    input: &IAudioCaptureClient,
    event: *mut c_void,
    channels: u32,
    buffer: &mut [f32],
    used: &mut usize,
    state: &mut ReadState,
    frame: &mut [f32],
    continuous: bool,
    mut report: impl FnMut(u32),
) -> i32 {
    if !(1..=8).contains(&channels) || *used > buffer.len() || frame.len() > buffer.len() {
        return ERROR;
    }
    // Always hold ~15 ms (3 × 5 ms frames) before releasing audio after open/underrun so
    // shared-mode 10 ms WASAPI loopback packets never beat against 5 ms pacing, regardless
    // of whether the client requested continuous silence packets.
    let prefill = (frame.len() * PREFILL_FRAME_MULT).min(buffer.len());
    let need = if state.primed { frame.len() } else { prefill };
    if *used < need {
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
        // When audio is active (partial samples already buffered or recently
        // active), wait briefly up to 4 ms for the next WASAPI packet instead
        // of injecting 0ms silence or skipping an RTP tick on 10ms cadence jitter.
        if state.primed
            && *used < frame.len()
            && (*used > 0 || state.recent_active_ticks > 0)
        {
            let deadline = Instant::now() + Duration::from_millis(BRIEF_WAIT_MS);
            while *used < frame.len() {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let wait_ms = (remaining.as_millis() as u32).max(1);
                match unsafe { WaitForSingleObjectEx(event, wait_ms, 0) } {
                    WAIT_OBJECT_0 | WAIT_TIMEOUT => {
                        let status = unsafe { drain(input, channels, buffer, used, &mut report) };
                        if status != OK {
                            return status;
                        }
                        if Instant::now() >= deadline {
                            break;
                        }
                    }
                    _ => return ERROR,
                }
            }
        }
    }
    if !state.primed {
        if *used >= prefill {
            state.primed = true;
        } else {
            if !continuous {
                return TIMEOUT;
            }
            frame.fill(0.);
            return OK;
        }
    }
    if *used >= frame.len() {
        state.stale_partial = 0;
        state.recent_active_ticks = RECENT_ACTIVE_TICKS;
        let n = frame.len();
        frame.copy_from_slice(&buffer[..n]);
        buffer.copy_within(n..*used, 0);
        *used -= n;
        return OK;
    }
    if !continuous {
        if *used == 0 && state.recent_active_ticks > 0 {
            report(REPORT_TIMEOUT_SKIP);
        }
        state.recent_active_ticks = state.recent_active_ticks.saturating_sub(1);
        if *used == 0 && state.recent_active_ticks == 0 {
            state.primed = false;
        }
        return TIMEOUT;
    }
    if *used == 0 {
        state.stale_partial = 0;
        if state.recent_active_ticks > 0 {
            state.recent_active_ticks -= 1;
            report(REPORT_ZERO_FILL);
        } else {
            // Only drop out of primed mode once playback has genuinely gone idle;
            // a single delayed WASAPI callback should not trigger a 15 ms re-prefill pop.
            state.primed = false;
        }
        frame.fill(0.);
        return OK;
    }
    // Hold partial samples for one tick so the next 5 ms cycle can emit a
    // full contiguous frame without hard zero-padding clicks.
    state.stale_partial = state.stale_partial.saturating_add(1);
    if state.stale_partial < STALE_PARTIAL_LIMIT {
        return TIMEOUT;
    }
    // Playback actually stopped mid-packet: smoothly fade out the remaining
    // tail to avoid a DC pop, then pad with silence.
    let n = *used;
    frame[..n].copy_from_slice(&buffer[..n]);
    fade_out_tail(&mut frame[..n], channels as usize);
    frame[n..].fill(0.);
    *used = 0;
    state.stale_partial = 0;
    state.recent_active_ticks = 0;
    report(REPORT_STALE_PARTIAL_FADE);
    OK
}

/// Sunshine-style single-clock event-driven read: the WASAPI loopback event
/// handle owns the clock. Drains all ready packets immediately, waits on the
/// endpoint event only when fewer than `frame.len()` samples are buffered, and
/// emits every complete frame without fighting a separate software timer.
pub(crate) fn read_event_driven(
    input: &IAudioCaptureClient,
    event: *mut c_void,
    channels: u32,
    buffer: &mut [f32],
    used: &mut usize,
    frame: &mut [f32],
    timeout_ms: u32,
    continuous: bool,
    mut report: impl FnMut(u32),
) -> i32 {
    if !(1..=8).contains(&channels) || *used > buffer.len() || frame.len() > buffer.len() {
        return ERROR;
    }
    let pop = |buffer: &mut [f32], used: &mut usize, frame: &mut [f32]| {
        let n = frame.len();
        frame.copy_from_slice(&buffer[..n]);
        buffer.copy_within(n..*used, 0);
        *used -= n;
        OK
    };
    if *used >= frame.len() {
        return pop(buffer, used, frame);
    }
    let status = unsafe { drain(input, channels, buffer, used, &mut report) };
    if status != OK {
        return status;
    }
    if *used >= frame.len() {
        return pop(buffer, used, frame);
    }
    let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
    while *used < frame.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let wait_ms = (remaining.as_millis() as u32).max(1);
        match unsafe { WaitForSingleObjectEx(event, wait_ms, 0) } {
            WAIT_OBJECT_0 => {
                let status = unsafe { drain(input, channels, buffer, used, &mut report) };
                if status != OK {
                    return status;
                }
            }
            WAIT_TIMEOUT => break,
            _ => return ERROR,
        }
    }
    if *used >= frame.len() {
        return pop(buffer, used, frame);
    }
    if continuous {
        if *used > 0 {
            let n = (*used).min(frame.len());
            frame[..n].copy_from_slice(&buffer[..n]);
            frame[n..].fill(0.);
            fade_out_tail(&mut frame[..n], channels as usize);
            buffer.copy_within(n..*used, 0);
            *used -= n;
            report(REPORT_STALE_PARTIAL_FADE);
        } else {
            frame.fill(0.);
            report(REPORT_ZERO_FILL);
        }
        return OK;
    }
    report(REPORT_TIMEOUT_SKIP);
    TIMEOUT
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_samples_drops_oldest_on_overflow_and_preserves_newest() {
        let mut buf = [0.0f32; 8]; // 4 stereo frames
        let mut used = 0;
        assert!(!append_samples(&mut buf, &mut used, Some(&[1.0, 2.0, 3.0, 4.0]), 4, 2));
        assert_eq!(used, 4);
        assert_eq!(&buf[..used], &[1.0, 2.0, 3.0, 4.0]);

        // Appending 6 more samples (3 frames) overflows capacity 8: oldest 2 samples dropped.
        assert!(append_samples(
            &mut buf,
            &mut used,
            Some(&[5.0, 6.0, 7.0, 8.0, 9.0, 10.0]),
            6,
            2
        ));
        assert_eq!(used, 8);
        assert_eq!(&buf[..used], &[3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0]);
    }

    #[test]
    fn append_samples_oversized_packet_keeps_newest_tail() {
        let mut buf = [0.0f32; 4]; // 2 stereo frames
        let mut used = 2;
        buf[..2].copy_from_slice(&[1.0, 2.0]);
        assert!(append_samples(
            &mut buf,
            &mut used,
            Some(&[10.0, 11.0, 12.0, 13.0, 14.0, 15.0]),
            6,
            2
        ));
        assert_eq!(used, 4);
        assert_eq!(&buf[..used], &[12.0, 13.0, 14.0, 15.0]);
    }

    #[test]
    fn append_samples_silent_overflow_fills_newest_with_zeros() {
        let mut buf = [1.0f32; 4];
        let mut used = 4;
        assert!(append_samples(&mut buf, &mut used, None, 2, 2));
        assert_eq!(used, 4);
        assert_eq!(buf, [1.0, 1.0, 0.0, 0.0]);
    }
}
