use std::ffi::c_void;

const RECOVERY_INTERVAL: u32 = 200;
const MAX_PENDING_MS: i32 = 80;
const MAX_QUEUED_PACKETS: u32 = 16;

// The audio callbacks own recovery state. The window thread supplies its mute
// setting through a separate atomic without changing the playback state.
#[repr(C)]
#[derive(Default)]
pub struct AudioRecovery {
    pub phase: u32,
    pub drop_end_ms: u32,
    pub started: bool,
    pub dropping: bool,
}

#[repr(C)]
pub struct AudioSample {
    pub set_priority: bool,
    pub play: bool,
    pub drop_ended: bool,
}

#[no_mangle]
pub extern "C" fn pl_client_audio_begin(
    state: &mut AudioRecovery,
    now_ms: u32,
    muted: bool,
) -> AudioSample {
    let set_priority = !state.started;
    let drop_ended = state.dropping && (state.drop_end_ms.wrapping_sub(now_ms) as i32) <= 0;
    if drop_ended {
        state.dropping = false;
    }
    if state.dropping {
        return AudioSample {
            set_priority,
            play: false,
            drop_ended: false,
        };
    }

    state.started = true;
    state.phase = (state.phase + 1) % RECOVERY_INTERVAL;
    AudioSample {
        set_priority,
        play: !muted,
        drop_ended,
    }
}

#[no_mangle]
pub extern "C" fn pl_client_audio_should_retry(state: &AudioRecovery) -> bool {
    state.started && state.phase == 0
}

#[no_mangle]
pub extern "C" fn pl_client_audio_reinitialized(
    state: &mut AudioRecovery,
    start_ms: u32,
    stop_ms: u32,
) {
    state.drop_end_ms = stop_ms.wrapping_add(stop_ms.wrapping_sub(start_ms));
    state.dropping = true;
}

#[repr(C)]
pub struct SdlAudioOps {
    pub pending_ms: unsafe extern "C" fn() -> i32,
    pub stopped: unsafe extern "C" fn(*mut c_void) -> bool,
    pub queued_bytes: unsafe extern "C" fn(*mut c_void) -> u32,
    pub delay_ms: unsafe extern "C" fn(u32),
    pub enqueue: unsafe extern "C" fn(*mut c_void, u32),
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_audio_sdl_submit(
    ops: &SdlAudioOps,
    device: *mut c_void,
    packet_bytes: u32,
    written_bytes: u32,
) -> bool {
    if written_bytes == 0 || (ops.pending_ms)() > MAX_PENDING_MS {
        return true;
    }
    if packet_bytes == 0 {
        return false;
    }
    if (ops.stopped)(device) {
        return false;
    }
    // Shed excess packets without blocking the receive/decode thread in a spin-wait loop.
    if (ops.queued_bytes)(device) / packet_bytes > MAX_QUEUED_PACKETS {
        return true;
    }
    (ops.enqueue)(device, written_bytes);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_deadline_zero_is_a_valid_wrapped_tick() {
        let mut state = AudioRecovery::default();
        pl_client_audio_begin(&mut state, u32::MAX - 2, false);
        pl_client_audio_reinitialized(&mut state, u32::MAX - 3, u32::MAX - 1);
        assert_eq!(state.drop_end_ms, 0);
        assert!(!pl_client_audio_begin(&mut state, u32::MAX, false).play);
        let sample = pl_client_audio_begin(&mut state, 0, false);
        assert!(sample.play && sample.drop_ended);
    }

    #[test]
    fn sdl_submit_tolerates_jitter_and_sheds_without_spin_wait() {
        use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

        static PENDING_MS: AtomicI32 = AtomicI32::new(0);
        static QUEUED_BYTES: AtomicU32 = AtomicU32::new(0);
        static DELAY_CALLS: AtomicU32 = AtomicU32::new(0);
        static ENQUEUE_CALLS: AtomicU32 = AtomicU32::new(0);

        unsafe extern "C" fn pending_ms() -> i32 {
            PENDING_MS.load(Ordering::SeqCst)
        }
        unsafe extern "C" fn stopped(dev: *mut c_void) -> bool {
            !dev.is_null()
        }
        unsafe extern "C" fn queued_bytes(_: *mut c_void) -> u32 {
            QUEUED_BYTES.load(Ordering::SeqCst)
        }
        unsafe extern "C" fn delay_ms(_: u32) {
            DELAY_CALLS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe extern "C" fn enqueue(_: *mut c_void, _: u32) {
            ENQUEUE_CALLS.fetch_add(1, Ordering::SeqCst);
        }

        let ops = SdlAudioOps {
            pending_ms,
            stopped,
            queued_bytes,
            delay_ms,
            enqueue,
        };

        // 50ms pending is within the 80ms jitter-tolerant ceiling -> enqueued.
        PENDING_MS.store(50, Ordering::SeqCst);
        QUEUED_BYTES.store(480 * 4, Ordering::SeqCst);
        DELAY_CALLS.store(0, Ordering::SeqCst);
        ENQUEUE_CALLS.store(0, Ordering::SeqCst);
        assert!(unsafe { pl_client_audio_sdl_submit(&ops, std::ptr::null_mut(), 480, 480) });
        assert_eq!(ENQUEUE_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(DELAY_CALLS.load(Ordering::SeqCst), 0);

        // Over-queued SDL buffer sheds immediately without calling delay_ms.
        QUEUED_BYTES.store(480 * (MAX_QUEUED_PACKETS + 1), Ordering::SeqCst);
        assert!(unsafe { pl_client_audio_sdl_submit(&ops, std::ptr::null_mut(), 480, 480) });
        assert_eq!(ENQUEUE_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(DELAY_CALLS.load(Ordering::SeqCst), 0);

        // Above 80ms pending drops cleanly.
        PENDING_MS.store(81, Ordering::SeqCst);
        QUEUED_BYTES.store(0, Ordering::SeqCst);
        assert!(unsafe { pl_client_audio_sdl_submit(&ops, std::ptr::null_mut(), 480, 480) });
        assert_eq!(ENQUEUE_CALLS.load(Ordering::SeqCst), 1);

        // Stopped device returns false.
        PENDING_MS.store(0, Ordering::SeqCst);
        assert!(!unsafe { pl_client_audio_sdl_submit(&ops, 1usize as *mut c_void, 480, 480) });
    }
}
